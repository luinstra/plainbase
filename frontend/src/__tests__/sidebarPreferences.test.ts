import { afterEach, describe, expect, it, vi } from "vitest";
import { readSidebarPreferences, readSidebarWidth, writeSidebarPreferences, writeSidebarWidth } from "../lib/sidebarPreferences";

afterEach(() => {
  vi.unstubAllGlobals();
  sessionStorage.clear();
  localStorage.clear();
});

describe("sidebar preferences", () => {
  it("round-trips the selected root and independent folder paths", () => {
    writeSidebarPreferences({
      selectedRoot: "extra",
      openFolders: {
        docs: ["guides"],
        extra: ["notes", "notes/archive"],
      },
    });

    expect(readSidebarPreferences()).toEqual({
      selectedRoot: "extra",
      openFolders: {
        docs: ["guides"],
        extra: ["notes", "notes/archive"],
      },
    });
  });

  it("discards a stored value with the wrong shape", () => {
    sessionStorage.setItem("pb-sidebar-state-v1", JSON.stringify({ selectedRoot: 42, openFolders: { docs: "guides" } }));

    expect(readSidebarPreferences()).toEqual({ selectedRoot: null, openFolders: {} });
  });

  it("keeps preferences in memory when session storage is denied", async () => {
    const denied = () => {
      throw new DOMException("denied", "SecurityError");
    };
    vi.stubGlobal("sessionStorage", { getItem: denied, setItem: denied } as unknown as Storage);
    vi.resetModules();

    const preferences = await import("../lib/sidebarPreferences");
    const value = { selectedRoot: "extra", openFolders: { extra: ["notes"] } };
    preferences.writeSidebarPreferences(value);

    expect(preferences.readSidebarPreferences()).toEqual(value);
  });

  it("keeps the width in its own local key, apart from the session state", () => {
    writeSidebarWidth(300);

    expect(readSidebarWidth()).toBe(300);
    expect(localStorage.getItem("pb-sidebar-width-v1")).toBe("300");
    expect(sessionStorage.getItem("pb-sidebar-state-v1")).toBeNull();
  });

  it("clamps a stored integer width and ignores anything else", () => {
    localStorage.setItem("pb-sidebar-width-v1", "9999");
    expect(readSidebarWidth()).toBe(480);
    localStorage.setItem("pb-sidebar-width-v1", "10");
    expect(readSidebarWidth()).toBe(224);
    for (const stored of ["", "wide", "300px", "-5", "1e3", "NaN"]) {
      localStorage.setItem("pb-sidebar-width-v1", stored);
      expect(readSidebarWidth(), JSON.stringify(stored)).toBeNull();
    }
  });

  it("keeps the width in memory when local storage is denied", async () => {
    const denied = () => {
      throw new DOMException("denied", "SecurityError");
    };
    vi.stubGlobal("localStorage", { getItem: denied, setItem: denied } as unknown as Storage);
    vi.resetModules();

    const preferences = await import("../lib/sidebarPreferences");
    preferences.writeSidebarWidth(320);

    expect(preferences.readSidebarWidth()).toBe(320);
  });

  it("lets a refused width write win over an older stored width", async () => {
    vi.stubGlobal("localStorage", {
      getItem: () => "300",
      setItem: () => {
        throw new DOMException("full", "QuotaExceededError");
      },
    } as unknown as Storage);
    vi.resetModules();

    const preferences = await import("../lib/sidebarPreferences");
    expect(preferences.readSidebarWidth()).toBe(300);
    preferences.writeSidebarWidth(320);

    expect(preferences.readSidebarWidth()).toBe(320);
  });
});
