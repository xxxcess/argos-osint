import React, { act } from "react";
import { renderToString } from "react-dom/server";
import { hydrateRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  IntelScrollFab,
  IntelStatusBar,
  JobsPanel,
  JobsTrigger,
} from "../src/shell/IntelShell";
import { fontFamilies } from "../src/shell/intel-fonts";
import {
  intelColors,
  intelNetworkThroughputColor,
  intelStatus,
} from "../src/shell/intel-theme";
import { paint, sheetProp } from "../../../vitest.test-support";

// @tag:testing — only the host viewport is controlled; render real RN components.
const viewport = vi.hoisted(() => ({ width: 1440 }));
vi.mock("react-native", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-native")>()),
  useWindowDimensions: () => ({
    width: viewport.width,
    height: 900,
    scale: 1,
    fontScale: 1,
  }),
}));
afterEach(() => {
  cleanup();
  viewport.width = 1440;
});

describe("Intel status bar", () => {
  it("reserves a non-shrinking 64px outer bar", () => {
    const { container } = render(<IntelStatusBar connected activeApp />);
    const bar = container.querySelector("#intel-status-bar")!;
    expect(sheetProp(bar, "height")).toBe("64px");
    expect(sheetProp(bar, "flexShrink")).toBe("0");
  });
  it("hydrates the server's narrow status tree at a wide browser viewport without recovery", async () => {
    viewport.width = 1440;
    const container = document.createElement("div");
    document.body.append(container);
    const element = <IntelStatusBar connected={false} activeApp={false} />;
    container.innerHTML = renderToString(element);
    expect(container.textContent).not.toContain("CPU");
    const errors: unknown[] = [];
    let root: Root | undefined;
    try {
      await act(async () => {
        root = hydrateRoot(container, element, {
          onRecoverableError: (error) => errors.push(error),
        });
      });
      expect(container.textContent).toContain("CPU");
      expect(container.textContent).toContain("OFFLINE");
      expect(errors).toEqual([]);
    } finally {
      await act(async () => root?.unmount());
      container.remove();
    }
  });
  it("formats measured metrics, preserving zero and distinguishing unavailable values", () => {
    render(
      <IntelStatusBar
        connected
        activeApp
        metrics={{
          cpuPercent: 0,
          memoryPercent: 45.4,
          diskPercent: null,
          networkKBps: 3376,
          platform: " macOS 26.0 ",
          chipset: " x86 · 16 cores ",
        }}
        clock="10:00:54 AM"
      />,
    );
    expect(screen.getByText("0%")).toBeVisible();
    expect(screen.getByText("45%")).toBeVisible();
    expect(screen.getByText("—")).toBeVisible();
    expect(screen.getByRole("group", { name: "NET 3376 KB/s" })).toBeVisible();
    expect(screen.getByText("3376 KB/s")).toBeVisible();
    expect(paint(screen.getByText("0%"), "color")).toBe(
      intelColors.success.toLowerCase(),
    );
    expect(paint(screen.getByText("45%"), "color")).toBe(
      intelColors.success.toLowerCase(),
    );
    expect(paint(screen.getByText("—"), "color")).toBe(
      intelColors.muted.toLowerCase(),
    );
    expect(paint(screen.getByText("3376 KB/s"), "color")).toBe(
      intelNetworkThroughputColor.toLowerCase(),
    );
    // Host OS and chipset never name the Home control; the fallback does.
    expect(screen.getByRole("button", { name: "Backend" })).toHaveTextContent(
      "Backend",
    );
    expect(screen.queryByText(/macOS|x86/)).not.toBeInTheDocument();
    expect(screen.getByLabelText("API connected")).toHaveTextContent("API_OK");
    expect(screen.getByText("10:00:54 AM")).toBeVisible();
  });

  it("applies the same pressure thresholds to the measured CPU, memory and disk percentages", () => {
    const { rerender } = render(
      <IntelStatusBar
        connected
        activeApp
        metrics={{ cpuPercent: 84.9, memoryPercent: 85, diskPercent: 95 }}
      />,
    );
    const reading = (label: string, display: string) =>
      within(screen.getByLabelText(label)).getByText(display, { exact: true });
    expect(paint(reading("CPU 85%, normal pressure", "85%"), "color")).toBe(
      intelColors.success.toLowerCase(),
    );
    expect(
      paint(reading("Memory 85%, elevated pressure", "85%"), "color"),
    ).toBe(intelColors.warning.toLowerCase());
    expect(paint(reading("Disk 95%, critical pressure", "95%"), "color")).toBe(
      intelColors.danger.toLowerCase(),
    );

    rerender(
      <IntelStatusBar
        connected
        activeApp
        metrics={{ cpuPercent: 94.9, memoryPercent: 100, diskPercent: 100.1 }}
      />,
    );
    expect(paint(reading("CPU 95%, elevated pressure", "95%"), "color")).toBe(
      intelColors.warning.toLowerCase(),
    );
    expect(
      paint(reading("Memory 100%, critical pressure", "100%"), "color"),
    ).toBe(intelColors.danger.toLowerCase());
    expect(paint(reading("Disk unavailable", "—"), "color")).toBe(
      intelColors.muted.toLowerCase(),
    );
  });

  it("does not invent telemetry and keeps the app tab hidden on Home", () => {
    render(<IntelStatusBar connected={false} activeApp={false} />);
    expect(
      screen.queryByRole("button", { name: "Bulletin" }),
    ).not.toBeInTheDocument();
    expect(screen.getByLabelText("API offline")).toHaveTextContent("OFFLINE");
    expect(screen.queryByText(/\d+%/)).not.toBeInTheDocument();
  });
  it("keeps network units on one row for a measured zero but does not imply a measurement when unavailable", () => {
    const { rerender } = render(
      <IntelStatusBar
        connected
        activeApp={false}
        metrics={{ networkKBps: 0 }}
      />,
    );
    expect(screen.getByRole("group", { name: "NET 0 KB/s" })).toBeVisible();
    rerender(<IntelStatusBar connected activeApp={false} />);
    expect(screen.getByRole("group", { name: "NET —" })).toBeVisible();
    expect(screen.queryByText("KB/s")).not.toBeInTheDocument();
  });

  it("names the Home control from the backend name, never from host details", () => {
    const { rerender } = render(
      <IntelStatusBar
        connected
        activeApp
        backendName="  Studio rack  "
        metrics={{ platform: "macOS 26.0", chipset: "x86 · 16 cores" }}
      />,
    );
    expect(screen.getByRole("button", { name: "Studio rack" })).toBeVisible();
    expect(screen.queryByText(/macOS|x86/)).not.toBeInTheDocument();
    rerender(
      <IntelStatusBar
        connected
        activeApp
        backendName="   "
        metrics={{ platform: "macOS 26.0" }}
      />,
    );
    expect(screen.getByRole("button", { name: "Backend" })).toBeVisible();
    expect(screen.getByRole("group", { name: "Backend host" })).toBeVisible();
  });

  it.each([768, 390, 320])(
    "keeps navigation and connection status at %ipx without metric clutter",
    async (width) => {
      viewport.width = width;
      const home = vi.fn();
      const intel = vi.fn();
      const user = userEvent.setup();
      render(
        <IntelStatusBar
          connected
          activeApp
          onHome={home}
          onIntel={intel}
          metrics={{ cpuPercent: 51 }}
        />,
      );
      expect(screen.queryByText("51%")).not.toBeInTheDocument();
      expect(screen.getByLabelText("API connected")).toBeVisible();
      const tab = screen.getByRole("button", { name: "Bulletin" });
      expect(tab).toHaveTextContent(width < 600 ? "Intel" : "intelligence");
      expect(tab).toHaveAttribute("aria-pressed", "true");
      await user.click(screen.getByRole("button", { name: "Backend" }));
      await user.click(screen.getByRole("button", { name: "Bulletin" }));
      expect(home).toHaveBeenCalledOnce();
      expect(intel).toHaveBeenCalledOnce();
    },
  );

  it("retains last valid metrics with a muted unsynced glyph and accessible details without a visible Stale label", () => {
    render(
      <IntelStatusBar
        connected
        activeApp
        metrics={{
          cpuPercent: 97,
          memoryPercent: 85,
          diskPercent: 22,
          networkKBps: 128,
        }}
        metricsUnsynced={{
          updatedAt: Date.UTC(2026, 10, 18, 12, 0, 0),
          reason: "HTTP 503",
        }}
      />,
    );
    for (const value of ["97%", "85%", "22%", "128 KB/s"]) {
      const reading = screen.getByText(value);
      expect(reading).toBeVisible();
      expect(paint(reading, "color")).toBe(intelColors.muted.toLowerCase());
    }
    expect(screen.getByLabelText("CPU 97%, last reported")).toBeVisible();
    const glyph = screen.getByLabelText(/Host metrics unsynced.*HTTP 503/);
    expect(glyph).toBeVisible();
    expect(glyph).toHaveTextContent("◇");
    expect(screen.queryByText(/stale/i)).not.toBeInTheDocument();
  });

  it("shows a muted unsynced connection glyph and local Retry control without a visible Stale banner", async () => {
    const retry = vi.fn();
    const user = userEvent.setup();
    render(
      <IntelStatusBar
        connected
        activeApp
        connectionUnsynced={{
          updatedAt: Date.UTC(2026, 10, 18, 12, 0, 0),
          reason: "HTTP 503",
        }}
        onRetryConnection={retry}
      />,
    );
    const glyph = screen.getByLabelText(/API connection unsynced.*HTTP 503/);
    expect(glyph).toBeVisible();
    expect(glyph).toHaveTextContent("◇");
    expect(screen.queryByText(/stale/i)).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Retry connection" }));
    expect(retry).toHaveBeenCalledOnce();
  });
});

describe("Intel scroll-to-bottom control", () => {
  it("appears only beyond 200px and activates the supplied scroll action", async () => {
    const onPress = vi.fn();
    const user = userEvent.setup();
    const { rerender } = render(
      <IntelScrollFab remaining={200} onPress={onPress} />,
    );
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
    rerender(<IntelScrollFab remaining={201} onPress={onPress} />);
    await user.click(screen.getByRole("button", { name: "Scroll to bottom" }));
    expect(onPress).toHaveBeenCalledOnce();
    rerender(<IntelScrollFab remaining={0} onPress={onPress} />);
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});

describe("Intel font platform boundary", () => {
  it("uses app-loaded CSS font variables only on web", () => {
    expect(fontFamilies("web").mono).toContain("var(--intel-mono");
    expect(fontFamilies("web").body).toContain("var(--intel-body");
  });

  it.each(["ios", "android"] as const)(
    "uses installed native families on %s",
    (platform) => {
      const families = fontFamilies(platform);
      expect(families.mono).toBe(platform === "ios" ? "Menlo" : "monospace");
      expect(families.body).toBe(platform === "ios" ? "System" : "sans-serif");
      expect(Object.values(families).join(" ")).not.toMatch(/var\(|,/);
    },
  );
});

describe("background job indicator", () => {
  it.each([
    "idle",
    "queued",
    "running",
    "succeeded",
    "failed",
    "stale",
  ] as const)(
    "shows %s status with matte paint and exposes a jobs region when open",
    (state) => {
      const jobs = [
        { id: "job", label: "Inferences", state, detail: "Model stage" },
      ];
      render(
        <>
          <JobsTrigger jobs={jobs} open onPress={() => {}} />
          <JobsPanel viewJobs={jobs} briefJobs={[]} open onClose={() => {}} />
        </>,
      );
      const trigger = screen.getByRole("button", { name: "Background jobs" });
      const dot = trigger.firstElementChild!;
      expect(paint(dot, "backgroundColor")).toBe(
        intelStatus[state].color.toLowerCase(),
      );
      expect(getComputedStyle(dot).boxShadow).toBe("none");
      expect(trigger).toHaveAttribute("aria-expanded", "true");
      expect(trigger).toHaveAttribute("aria-controls", "intel-jobs-pane");
      const panel = screen.getByRole("complementary", {
        name: "Background jobs",
      });
      expect(panel).toHaveTextContent("Inferences");
      expect(panel).toHaveTextContent("Model stage");
    },
  );
  it("keeps a background failure visible when another job succeeds, then updates its tone on recovery", () => {
    const { rerender } = render(
      <JobsTrigger
        jobs={[
          { id: "ready", label: "Full article", state: "succeeded" },
          { id: "broken", label: "Links", state: "failed" },
          { id: "active", label: "Inferences", state: "running" },
        ]}
        open={false}
        onPress={() => {}}
      />,
    );
    const dot = () =>
      screen.getByRole("button", { name: "Background jobs" })
        .firstElementChild!;
    expect(paint(dot(), "backgroundColor")).toBe(
      intelStatus.failed.color.toLowerCase(),
    );
    rerender(
      <JobsTrigger
        jobs={[{ id: "ready", label: "All stages", state: "succeeded" }]}
        open={false}
        onPress={() => {}}
      />,
    );
    expect(paint(dot(), "backgroundColor")).toBe(
      intelStatus.succeeded.color.toLowerCase(),
    );
    expect(getComputedStyle(dot()).boxShadow).toBe("none");
  });
});
