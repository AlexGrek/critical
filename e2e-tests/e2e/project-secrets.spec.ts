import { expect, test } from "@playwright/test";
import { loginAsRoot } from "./helpers/auth";

test("enable project secrets, create, view, edit and delete a credential", async ({ page }) => {
  await loginAsRoot(page);
  const id = `e2e_secrets_${Math.random().toString(36).slice(2, 10)}`;
  const project = `/api/v1/global/projects/${id}`;
  const secret = `/api/v1/projects/${id}/secrets/deploy-token`;
  const created = await page.request.post("/api/v1/global/projects", {
    data: { id, name: "Secrets E2E" },
  });
  expect(created.status()).toBe(201);

  try {
    await page.goto(`/p/${id}`);
    await page.getByTestId("project-add-feature-button").click();
    await page.getByTestId("feature-toggle-secrets").click();
    const tab = page.getByTestId("project-tab-secrets");
    await expect(tab).toBeVisible();
    await page.getByRole("button", { name: "Cancel" }).click();
    await tab.click();
    await page.getByTestId("add-project-secret").click();

    const form = page.getByTestId("project-secret-form");
    await form.getByLabel("Secret ID").fill("deploy-token");
    await form.getByLabel("Credential name").fill("DEPLOY_TOKEN");
    await form.getByLabel("Value", { exact: true }).fill("dummy-e2e-token");
    await form.getByRole("button", { name: "Save secret" }).click();

    const row = page.getByTestId("project-secret-deploy-token");
    await expect(row).toBeVisible();
    await expect(row).toContainText("Value");
    await expect(row).toContainText("$DEPLOY_TOKEN");

    await page.getByTestId("reveal-secret-deploy-token").click();
    await expect(page.getByTestId("secret-value-deploy-token-value")).toHaveText("dummy-e2e-token");
    await page.getByTestId("reveal-secret-deploy-token").click();
    await expect(page.getByTestId("secret-values-deploy-token")).toHaveCount(0);

    await page.getByTestId("edit-secret-deploy-token").click();
    await expect(form.getByRole("textbox", { name: "Value", exact: true })).toHaveValue("dummy-e2e-token");
    await form.getByRole("textbox", { name: "Value", exact: true }).fill("rotated-e2e-token");
    await form.getByRole("button", { name: "Save secret" }).click();
    await page.getByTestId("reveal-secret-deploy-token").click();
    await expect(page.getByTestId("secret-value-deploy-token-value")).toHaveText("rotated-e2e-token");

    await page.getByTestId("edit-secret-deploy-token").click();
    await form.getByRole("combobox", { name: "Type", exact: true }).selectOption("agent_file", { timeout: 5000 });
    await form.getByLabel("Path on the agent").fill("~/dummy-secret");
    await form.getByRole("combobox", { name: "Deliver as" }).selectOption("file", { timeout: 5000 });
    await form.getByRole("button", { name: "Save secret" }).click();
    await expect(row).toContainText("Agent file");
    await expect(page.getByTestId("secret-values-deploy-token")).toHaveCount(0);

    await row.getByRole("button", { name: "Delete secret" }).click();
    await form.getByRole("button", { name: "Delete secret" }).click();
    await expect(row).toHaveCount(0);
  } finally {
    await page.request.delete(secret);
    await page.request.delete(project);
  }
});
