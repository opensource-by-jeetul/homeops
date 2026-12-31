import { render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { expect, test } from "vitest";
import type { EndpointRef, Relation } from "../../lib/api";
import { RelationList } from "./Relations";

const ref = (key: string, resolved = true): EndpointRef => {
  const [kind, ns, name] = key.split("/") as [string, string, string];
  return { key, id: resolved ? key : null, kind, name, namespace: ns === "-" ? null : ns, health: resolved ? "ok" : null, resolved };
};
const rel = (from: string, to: string, rel_type: string, basis: Relation["basis"], toResolved = true): Relation => ({
  rel_type, basis, last_observed_at: new Date().toISOString(), evidence: [], from: ref(from), to: ref(to, toResolved),
});

test("unresolved Secret reference is labelled not verified, never shown as a link", () => {
  render(
    <MemoryRouter>
      <RelationList selfKey="Pod/shop/api" relations={[rel("Pod/shop/api", "Secret/shop/db-creds", "references", "declared", false)]} />
    </MemoryRouter>,
  );
  expect(screen.getByText("not verified")).toBeTruthy();
  expect(screen.queryByRole("link", { name: /db-creds/ })).toBeNull();
  expect(screen.getByText("declared")).toBeTruthy();
});

test("indirect (depth > 1) edges show both endpoints", () => {
  render(
    <MemoryRouter>
      <RelationList selfKey="Service/shop/api" relations={[rel("Pod/shop/api-1", "Node/-/n1", "runs_on", "declared")]} />
    </MemoryRouter>,
  );
  expect(screen.getByRole("link", { name: /api-1/ })).toBeTruthy();
  expect(screen.getByRole("link", { name: /n1/ })).toBeTruthy();
});

test("empty relations explain what was looked for", () => {
  render(<MemoryRouter><RelationList selfKey="x" relations={[]} /></MemoryRouter>);
  expect(screen.getByText("No relationships recorded")).toBeTruthy();
});
