import { expect, it, vi } from "vitest";
import { VisibleRequests } from "./visibleRequests";

it("keeps only current requests and ignores rejection after exit and re-entry", async () => {
  const requests = new VisibleRequests();
  const first = Promise.withResolvers<void>();
  const send = vi.fn(async (_key: string) => {}).mockReturnValueOnce(first.promise);
  requests.replace(["a", "a"], send);
  expect(send).toHaveBeenCalledTimes(1);
  requests.replace([], send);
  requests.replace(["a"], send);
  first.reject(new Error("old request"));
  await Promise.resolve();
  requests.replace(["a"], send);
  expect(send).toHaveBeenCalledTimes(2);
  for (let i = 0; i < 10000; i++) requests.replace([String(i)], send);
  expect(requests.size).toBe(1);
  requests.clear();
  expect(requests.size).toBe(0);
});
