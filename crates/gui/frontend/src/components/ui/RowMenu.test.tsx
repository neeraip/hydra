/** @vitest-environment jsdom */
import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ModalBackdrop } from "./ModalBackdrop";
import { RowMenu, type RowMenuItem } from "./RowMenu";

/**
 * The menu is drawn into the body, outside the dialog that holds its
 * trigger. Nothing moved focus to it, and the dialog keeps Tab to itself,
 * so a reader on the keyboard could open the menu and never reach it.
 */

const noop = () => {};

const ITEMS: RowMenuItem[] = [
  { label: "Move up", onSelect: noop, disabled: true },
  { label: "Rename", onSelect: noop },
  { label: "Duplicate", onSelect: noop, disabled: true },
  { label: "Export", onSelect: noop },
  { label: "Delete", onSelect: noop, danger: true },
];

function openInDialog(items: RowMenuItem[] = ITEMS) {
  render(
    <ModalBackdrop zIndex={1}>
      <button type="button">first</button>
      <RowMenu items={items} label="More" />
      <button type="button">last</button>
    </ModalBackdrop>,
  );
  const trigger = screen.getByLabelText("More");
  act(() => trigger.focus());
  fireEvent.click(trigger);
  return trigger;
}

/** Press a key where focus is, and say what then holds it. */
function press(key: string): string | null | undefined {
  fireEvent.keyDown(document.activeElement ?? document.body, { key });
  return document.activeElement?.textContent;
}

describe("RowMenu in colour", () => {
  it("fades an item that is off, and not the reason it is off", () => {
    // `textContrast.test.ts` holds the --text-* colours to 4.5:1.
    openInDialog([
      { ...ITEMS[0], disabledReason: "Already first" },
      { label: "Clear", onSelect: noop, detail: "Frees 2 GB" },
    ]);
    const item = screen.getByRole("menuitem", { name: /Move up/ });
    expect(item.style.color).toBe("var(--mark-faint)");
    for (const said of ["Already first", "Frees 2 GB"]) {
      expect(screen.getByText(said).style.color).toBe("var(--text-tertiary)");
    }
  });
});

describe("RowMenu on the keyboard", () => {
  it("opens on its first item that can be chosen", () => {
    openInDialog();
    expect(document.activeElement?.textContent).toBe("Rename");
  });

  it("waits to be placed before taking focus", () => {
    // Until then it is hidden, and a browser ignores focus on what is
    // hidden. jsdom does not, so this reads the menu's state at the call.
    const focused: string[] = [];
    const focus = vi
      .spyOn(HTMLElement.prototype, "focus")
      .mockImplementation(function (this: HTMLElement) {
        const menu = this.closest<HTMLElement>("[role=menu]");
        if (menu) focused.push(menu.style.visibility);
      });
    openInDialog();
    focus.mockRestore();
    expect(focused).toEqual(["visible"]);
  });

  it("closes from its trigger, which keeps focus", () => {
    const trigger = openInDialog();
    fireEvent.click(trigger);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("moves through the items that can be chosen, and wraps", () => {
    openInDialog();
    expect(press("ArrowDown")).toBe("Export");
    expect(press("ArrowDown")).toBe("Delete");
    expect(press("ArrowDown")).toBe("Rename");
    expect(press("ArrowUp")).toBe("Delete");
    expect(press("ArrowUp")).toBe("Export");
    expect(press("Home")).toBe("Rename");
    expect(press("End")).toBe("Delete");
  });

  it.each(["Escape", "Tab"])("closes on %s, back at its trigger", (key) => {
    const trigger = openInDialog();
    press(key);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("is back at its trigger before the choice acts", () => {
    // So a dialog the choice opens gives focus back to the row.
    const onSelect = vi.fn(() => document.activeElement);
    const trigger = openInDialog([{ label: "Rename", onSelect }]);
    fireEvent.click(document.activeElement as HTMLElement);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(onSelect).toHaveReturnedWith(trigger);
  });

  it("goes back to its trigger when a scroll closes it", () => {
    const trigger = openInDialog();
    fireEvent.scroll(window);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("leaves focus to whatever was clicked outside it", () => {
    openInDialog();
    const last = screen.getByText("last");
    act(() => last.focus());
    fireEvent.mouseDown(last);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(last);
  });

  it("holds focus itself when nothing in it can be chosen", () => {
    const trigger = openInDialog([ITEMS[0]]);
    expect(document.activeElement).toBe(screen.getByRole("menu"));
    press("ArrowDown");
    expect(document.activeElement).toBe(screen.getByRole("menu"));
    press("Escape");
    expect(document.activeElement).toBe(trigger);
  });
});
