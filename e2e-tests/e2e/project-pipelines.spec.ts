import { expect, test } from "@playwright/test";
import { loginAsRoot } from "./helpers/auth";

test("manage a pipeline, discover an entry, follow its log and cancel the run", async ({ page }) => {
  await loginAsRoot(page);
  const project = `e2e_pipeline_${Math.random().toString(36).slice(2, 10)}`;
  const projectApi = `/api/v1/global/projects/${project}`;
  const scoped = `/api/v1/projects/${project}`;
  const created = await page.request.post("/api/v1/global/projects", {
    data: { id: project, name: "Pipeline E2E", enabled_services: ["pipelines"] },
  });
  expect(created.status()).toBe(201);
  try {
    await page.goto(`/p/${project}`);
    await page.getByTestId("project-tab-pipelines").click();
    await page.getByTestId("open-project-pipelines").click();
    await page.getByTestId("pipeline-create").click();
    await page.getByLabel("Pipeline ID").fill("ci");
    await page
      .getByLabel("JavaScript", { exact: true })
      .fill('function check() { run("echo ready"); run("sleep 20") }\nCI = [check]');
    await page.getByTestId("pipeline-save").click();
    await expect(page.getByTestId("pipeline-entry")).toHaveValue("CI");
    await page.getByTestId("pipeline-edit").click();
    await page.getByLabel("Name", { exact: true }).fill("Continuous integration");
    await page.getByTestId("pipeline-save").click();
    await expect(page.getByRole("heading", { name: "Continuous integration" })).toBeVisible();
    await page.getByTestId("run-branch").fill("feature/ci");
    await expect(page.getByTestId("pipeline-start")).toBeDisabled();
    await page.getByTestId("discover-entries").click();
    await page.getByTestId("pipeline-entry").selectOption("check");

    await page.getByTestId("pipeline-start").click();
    await expect(page.getByRole("heading", { name: "ci / check" })).toBeVisible();
    await expect(page.getByText("ready", { exact: true })).toBeVisible({ timeout: 15000 });
    const runId = new URL(page.url()).pathname.split("/").pop();
    await page.getByTestId("cancel-run").click();
    await expect(page.getByTestId("run-status")).toHaveText("canceled", { timeout: 10000 });
    await expect(page.getByTestId("cancel-run")).toHaveCount(0);
    await page.getByTestId("run-history").click();
    await expect(page.getByTestId(`run-${runId}`)).toBeVisible();

    await page.getByTestId("pipeline-ci").click();
    await page.getByTestId("pipeline-edit").click();
    await page.getByTestId("pipeline-source").selectOption("repo");
    await page.getByLabel("File path").fill("ci/build.js");
    await page.getByTestId("pipeline-save").click();
    await expect(page.getByRole("heading", { name: "Repository source" })).toBeVisible();
    await expect(page.getByRole("alert")).toBeVisible(); // Project has no repositories.
    await page.getByTestId("pipeline-delete").click();
    await page.getByTestId("confirm-pipeline-delete").click();
    await expect(page.getByText("No pipelines defined for this project.")).toBeVisible();
  } finally {
    await page.request.delete(`${scoped}/pipelines/ci`);
    await page.request.delete(projectApi);
  }
});

test("replay a completed run from its URL using byte offsets on a narrow screen", async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 800 });
  await loginAsRoot(page);
  const base = "**/api/v1/projects/example/pipeline_runs/finished";
  await page.route("**/api/v1/accesscheck/me/acls", (route) =>
    route.fulfill({
      json: {
        is_godmode: false,
        projects: [
          {
            id: "example",
            permission: {},
            scoped_grants: [{ scope: "pipelines", permission: { can_create: false, can_modify: false } }],
          },
        ],
      },
    }),
  );
  await page.route(base, (route) =>
    route.fulfill({
      json: {
        id: "finished",
        pipeline: "ci",
        entry: "BUILD",
        status: "succeeded",
        created_at: "2026-01-01T12:00:00Z",
        steps: [
          {
            name: "build",
            status: "succeeded",
            calls: [{ command: "echo ready", capability: "shell.any", status: "succeeded", exit_code: 0 }],
          },
        ],
      },
    }),
  );
  const offsets: string[] = [];
  await page.route(`${base}/logs/0/0?*`, (route) => {
    const offset = new URL(route.request().url()).searchParams.get("offset")!;
    offsets.push(offset);
    return route.fulfill({
      json:
        offset === "0"
          ? { log: "✓", next_offset: 3, done: false }
          : { log: " ready", next_offset: 9, done: true },
    });
  });
  await page.goto("/p/example/pipelines/runs/finished");
  await expect(page.getByText("✓ ready", { exact: true })).toBeVisible();
  expect([...new Set(offsets)]).toEqual(["0", "3"]);
  await expect(page.getByTestId("run-status")).toHaveText("succeeded");

  await page.route("**/api/v1/projects/example/pipelines", (route) => route.fulfill({ json: { items: [] } }));
  await page.route("**/api/v1/projects/example/pipeline_runs", (route) =>
    route.fulfill({ json: { items: [] } }),
  );
  await page.getByTestId("run-history").click();
  await expect(page.getByText("No pipelines defined for this project.")).toBeVisible();
  await expect(page.getByTestId("pipeline-create")).toHaveCount(0);
});
