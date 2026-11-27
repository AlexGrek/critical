import { expect, test } from "@playwright/test";
import { loginAsRoot } from "./helpers/auth";

test("create a ticket, move it on the board, and delete it", async ({ page }) => {
  await loginAsRoot(page);
  const id = `e2e_tickets_${Math.random().toString(36).slice(2, 10)}`;
  const project = `/api/v1/global/projects/${id}`;
  const groups = `/api/v1/projects/${id}/ticketgroups`;
  const board = `/p/${id}/tickets`;

  const created = await page.request.post("/api/v1/global/projects", {
    data: { id, name: "Ticket E2E", enabled_services: ["tasks"] },
  });
  expect(created.status()).toBe(201);

  try {
    const group = await page.request.post(groups, {
      data: {
        id: "BUG", name: "Bugs", ticket_types: [{
          name: "Bug",
          statuses: [{ name: "Open", category: "todo" }, { name: "Resolved", category: "done" }],
          fields: [{ name: "Severity", field_type: "single_select", required: true, options: ["High", "Low"] }],
        }],
      },
    });
    expect(group.status()).toBe(201);
    await page.goto(`/p/${id}`);
    await page.getByTestId("project-tab-tasks").click();
    await page.getByTestId("manage-tickets-button").click();
    await page.getByTestId("new-ticket").click();
    await page.getByTestId("ticket-title").fill("Keyboard focus broken");
    await page.getByLabel("Severity", { exact: true }).selectOption("High");
    await page.getByTestId("ticket-save").click();
    await expect(page).toHaveURL(`${board}/BUG-1`);

    await page.getByTestId("ticket-status").selectOption("Resolved");
    await page.getByTestId("ticket-save").click();
    await expect(page.getByRole("status")).toContainText("Ticket saved");
    await page.getByRole("link", { name: "Tickets", exact: true }).click();
    await expect(page.getByTestId("board-done").getByTestId("ticket-link-BUG-1")).toBeVisible();
    await page.getByLabel("Search tickets").fill("keyboard");
    await page.getByRole("button", { name: "List", exact: true }).click();
    await page.getByTestId("ticket-link-BUG-1").click();
    await page.getByRole("button", { name: "Delete ticket" }).click();
    await page.getByTestId("confirm-ticket-delete").click();
    await expect(page).toHaveURL(board);
    await expect(page.getByTestId("ticket-link-BUG-1")).toHaveCount(0);
  } finally {
    await page.request.delete(project);
  }
});
