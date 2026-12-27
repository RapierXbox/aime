import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { MailRef } from "@/bindings";
import { TooltipProvider } from "@/components/ui/tooltip";
import { numbersOf, withoutCitations, withoutHalf } from "./blocks/citations";
import { AnswerContext, ChatContext } from "./blocks/context";
import Markdown from "./Markdown";

vi.mock("@/bindings", () => ({ commands: {} }));
vi.stubGlobal(
  "ResizeObserver",
  class {
    observe() {}
    unobserve() {}
    disconnect() {}
  },
);

const mail = (n: number): MailRef => ({
  n,
  account_id: "1",
  message_id: `id${n}`,
  subject: `Subject ${n}`,
  from: `Sender ${n} <s${n}@example.com>`,
  date: 0,
});
const mails = { 3: mail(3), 7: mail(7) };
const openMail = vi.fn();

const show = (text: string, streaming = false) => {
  const around = (children: ReactNode) => (
    <TooltipProvider>
      <ChatContext
        value={{
          chatId: "c",
          mails,
          working: streaming,
          openMail,
          openDraft: () => {},
        }}
      >
        <AnswerContext
          value={{ numbers: numbersOf([text], mails), open: true, picked: [] }}
        >
          {children}
        </AnswerContext>
      </ChatContext>
    </TooltipProvider>
  );
  return render(around(<Markdown text={text} streaming={streaming} />))
    .container;
};

afterEach(cleanup);

describe("citations", () => {
  it("numbers mails as they come up and opens them", () => {
    const { textContent } = show("Later [m7]. First [m3], again [m7].");
    expect(textContent).toBe("Later1. First2, again1.");
    fireEvent.click(screen.getByRole("button", { name: "Mail 2: Subject 3" }));
    expect(openMail).toHaveBeenCalledWith(mails[3]);
  });

  it.each([
    ["Both [m3, m7] end", "Both12 end"],
    ["Both [m3][m7] end", "Both12 end"],
    ["Both [m3] [m7, m3] end", "Both12 end"],
    ["**Bold** [m3] end", "Bold1 end"],
    ["Unknown [m99] and [m3, m99].", "Unknown and1."],
    ["[m3]: Offer", "1: Offer"],
    ["Code `a[m3]` and [m7]", "Code a[m3] and1"],
    ["```\nb[m3]\n```", "b[m3]\n"],
  ])("reads %j", (text, expected) => {
    expect(show(text).textContent).toBe(expected);
  });

  it.each(["Word [", "Word [m", "Word [m3", "Word [m3, ", "Word [m3, m"])(
    "does not flash the start of one in %j",
    (text) => {
      expect(show(text, true).textContent?.trimEnd()).toBe("Word");
    },
  );

  it("leaves them out of a copy, but not out of code", () => {
    expect(withoutCitations("Yes [m3][m7], `a[m3]`.")).toBe("Yes, `a[m3]`.");
  });
});

describe("untrusted text", () => {
  it.each([
    "![alt](https://evil.example/x.png)",
    "![alt](data:image/png;base64,AAAA)",
    '<img src="https://evil.example/x.png">',
    "[![alt](https://evil.example/x.png)](https://evil.example)",
    "![alt][r]\n\n[r]: https://evil.example/x.png",
    "![alt](https://evil.example/x.png",
  ])("loads nothing for %j", (text) => {
    for (const streaming of [true, false]) {
      show(text, streaming);
      expect(
        document.querySelector("img, picture, iframe, link, style, [src]"),
      ).toBeNull();
      cleanup();
    }
  });

  it.each([
    ["https://Evil.Example/%61?q=1", "https://evil.example/%61?q=1"],
    ["https://b\u0430nk.example", "https://xn--bnk-6cd.example/"],
    ["//evil.example", "https://evil.example/"],
    ["mailto:a@evil.example", "mailto:a@evil.example"],
  ])("shows where %j leads instead of going there", (href, target) => {
    const container = show(`[your bank](${href})`);
    expect(container.querySelector("a, [href]")).toBeNull();
    expect(screen.queryByText(target)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "your bank" }));
    screen.getByText(target);
    screen.getByRole("button", { name: "Copy" });
  });

  it.each([
    "[text](javascript:alert(1))",
    "[text](/settings)",
    "[text](tel:123)",
    "[text](https://bank.example@evil.example)",
    "[text](streamdown:x)",
  ])("shows %j as text", (link) => {
    const container = show(link);
    expect(container.textContent).toBe("text");
    expect(container.querySelector("a, button")).toBeNull();
  });
});

it("shows the plain text of what is nested too deep to draw", () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const text = "> ".repeat(5000) + "Hi";
  expect(show(text).textContent).toContain("Hi");
  vi.restoreAllMocks();
  cleanup();
  // this would be drawn, but not by every browser
  const deep = show("> ".repeat(300) + "Hi [m3]");
  expect(deep.textContent).toContain("Hi");
  expect(deep.querySelectorAll("blockquote").length).toBeLessThan(100);
});

it("reads a long row of spaces in no time", () => {
  const text = `a${" ".repeat(100_000)}b`;
  const start = performance.now();
  withoutHalf(text);
  withoutCitations(text);
  numbersOf([text], mails);
  expect(performance.now() - start).toBeLessThan(500);
});

describe("numbered replies", () => {
  it.each([true, false])(
    "renders a standalone number as text (streaming %s)",
    (streaming) => {
      const reply = show("20.", streaming);
      expect(reply.querySelector("p")?.textContent).toBe("20.");
      expect(reply.querySelector("ol")).toBeNull();
    },
  );

  it("allows room for the widest marker in a numbered list", () => {
    const list = show("99. First\n100. Second").querySelector("ol");
    expect(list?.start).toBe(99);
    expect(list?.style.paddingInlineStart).toBe("4.5ch");
  });
});
