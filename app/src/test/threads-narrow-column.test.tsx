import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { I18nProvider } from "../i18n";
import { LastReply, lastReplyParts } from "../components/MailMessage";

const mailboxCss = readFileSync(
  path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../styles/mailbox.css"),
  "utf8",
);

function chanlistBlock(width: number): string {
  const start = mailboxCss.indexOf(`@container chanlist (max-width: ${width}px) {`);
  expect(start).toBeGreaterThan(-1);
  const end = mailboxCss.indexOf("\n}\n", start);
  return mailboxCss.slice(start, end);
}

afterEach(() => {
  cleanup();
  render(<I18nProvider preference="en">{null}</I18nProvider>);
  cleanup();
});

describe("a narrow Threads list column", () => {
  it.each([
    ["en", "Last reply ", ""],
    ["zh-Hans", "最后回复 ", ""],
    ["zh-Hant", "最後回覆 ", ""],
  ])("splits the %s 'last reply' words around the time", (language, before, after) => {
    render(<I18nProvider preference={language}>{null}</I18nProvider>);
    expect(lastReplyParts()).toEqual([before, after]);
  });

  it("keeps the full sentence as text, with the time in its own span", () => {
    render(
      <I18nProvider preference="en">
        <LastReply ago="just now" />
      </I18nProvider>,
    );
    const ago = screen.getByText("just now");
    expect(ago).toHaveClass("sm-summary-ago");
    expect(ago.parentElement).toHaveTextContent("Last reply just now");
    expect(ago.parentElement?.querySelector(".sm-summary-word")).toHaveTextContent("Last reply");
  });

  it("follows the list column, not the window", () => {
    expect(mailboxCss).toMatch(/\.chan-main \{[^}]*container-type: inline-size;[^}]*container-name: chanlist;/);
    const mainpane = mailboxCss.slice(mailboxCss.indexOf("@container mainpane (max-width: 640px)"));
    expect(mainpane.slice(0, mainpane.indexOf("\n}\n"))).not.toContain(".chan-foot");
  });

  it("stacks the message box, then keeps only Send's icon", () => {
    expect(chanlistBlock(600)).toMatch(/\.chan-foot \.mc \{\s*grid-template-columns: minmax\(0, 1fr\);/);
    expect(chanlistBlock(600)).toMatch(/\.chan-foot \.mc-bar \{[^}]*flex-wrap: wrap;/);
    expect(chanlistBlock(400)).toMatch(/\.mc-send > \.mc-send-lbl,\s*\.pthreads \.chan-foot \.mc-send > kbd \{\s*display: none;/);
  });

  it("reads a row's replies on one line and Resolve as an icon in the header", () => {
    expect(mailboxCss).toMatch(/\.sm-summary \{[^}]*white-space: nowrap;/);
    expect(mailboxCss).toMatch(/\.sm-summary-last \{[^}]*text-overflow: ellipsis;/);
    const narrow = chanlistBlock(460);
    expect(narrow).toMatch(/\.sm-summary-word \{\s*display: none;/);
    expect(narrow).toMatch(/\.sm-h > \.sm-status \{[^}]*position: absolute;/);
    expect(narrow).toMatch(/\.mb-status-lbl \{\s*display: none;/);
  });
});
