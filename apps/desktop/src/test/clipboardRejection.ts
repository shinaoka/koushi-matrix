// #2537: a rejected clipboard write must never escape as an unhandled promise
// rejection, so the copy actions are exercised with a clipboard that rejects.
//
// The writer is a plain function recording its calls rather than a `vi.fn`:
// Vitest tracks the results of a mock, and a rejection created inside one is
// therefore never reported as unhandled, which would hide exactly the defect
// these tests look for.
export async function withRejectingClipboard(
  interact: () => void | Promise<void>
): Promise<{ calls: string[]; rejections: unknown[] }> {
  const calls: string[] = [];
  const rejections: unknown[] = [];
  const originalClipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: {
      writeText: (value: string): Promise<void> => {
        calls.push(value);
        return Promise.reject(new Error("clipboard denied"));
      }
    }
  });
  const onUnhandled = (reason: unknown) => {
    rejections.push(reason);
  };
  process.on("unhandledRejection", onUnhandled);
  try {
    await interact();
    // Lets the pending clipboard promise settle before the rejections are read.
    await new Promise((resolve) => setTimeout(resolve, 0));
    return { calls, rejections };
  } finally {
    process.off("unhandledRejection", onUnhandled);
    if (originalClipboard) Object.defineProperty(navigator, "clipboard", originalClipboard);
    else Reflect.deleteProperty(navigator, "clipboard");
  }
}
