import assert from "node:assert/strict";
import test from "node:test";
import { applyGatewayStatus, RequestVersions } from "../src/requestVersions.ts";

test("runtime, quota and route refreshes discard old success and errors", async () => {
  for (const resource of ["runtime", "quota", "routes"]) {
    const versions = new RequestVersions();
    const older = Promise.withResolvers();
    const newer = Promise.withResolvers();
    const values = [];
    const first = versions.read(resource, () => older.promise, value => values.push(value));
    const second = versions.read(resource, () => newer.promise, value => values.push(value));
    newer.resolve("current");
    await second;
    older.resolve("expired");
    await first;
    assert.deepEqual(values, ["current"]);

    const failed = Promise.withResolvers();
    const third = versions.read(resource, () => failed.promise, value => values.push(value));
    const other = versions.next(resource);
    failed.reject(new Error("outdated"));
    await third;
    assert.equal(other(), true);
    assert.deepEqual(values, ["current"]);
  }
});

test("late model verification loses its connection and model versions", () => {
  const versions = new RequestVersions();
  const originalConnection = versions.observe("connection:mimocode");
  const originalTest = versions.next("model:mimocode/one");
  assert.equal(originalConnection() && originalTest(), true);
  versions.next("connection:mimocode");
  assert.equal(originalConnection() && originalTest(), false);
  const current = versions.observe("connection:mimocode");
  const replacementTest = versions.next("model:mimocode/one");
  versions.next("model:mimocode/one");
  assert.equal(current() && replacementTest(), false);
  assert.equal(versions.observe("connection:codex")(), true);
});

test("tray and IPC snapshots share the latest gateway revision", () => {
  const status = [];
  const render = value => status.push(value);
  let revision = applyGatewayStatus({ running: true, revision: 5 }, -1, render);
  revision = applyGatewayStatus({ running: false, revision: 3 }, revision, render);
  revision = applyGatewayStatus({ running: false, revision: 6 }, revision, render);
  revision = applyGatewayStatus({ running: true, revision: 5 }, revision, render);
  assert.equal(revision, 6);
  assert.deepEqual(status, [true, false]);
});
