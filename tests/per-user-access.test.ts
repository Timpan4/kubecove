import { expect, spyOn, test } from "bun:test";
import { freePort } from "../e2e/per-user-access/api-server";

test("parallel control planes never reuse a port before the child binds it", () => {
  const listener = Bun.listen({ hostname: "127.0.0.1", port: 0, socket: { data() {} } });
  // Simulate the OS returning the same port after the first probe releases it.
  const listen = spyOn(Bun, "listen").mockReturnValueOnce(listener).mockReturnValueOnce(listener);
  try {
    const first = freePort();
    expect(first).toBe(listener.port);
    expect(freePort()).not.toBe(first);
  } finally {
    listen.mockRestore();
    listener.stop(true);
  }
});
