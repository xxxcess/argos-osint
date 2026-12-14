import React from "react";
import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { HomeView } from "../src/views/HomeView";

describe("Home Intel launcher", () => {
  it("opens independent Bulletin and Topology destinations from the keyboard", async () => {
    const onOpenBulletin = vi.fn();
    const onExploreTopology = vi.fn();
    const user = userEvent.setup();
    render(
      <HomeView
        onOpenBulletin={onOpenBulletin}
        onExploreTopology={onExploreTopology}
      />,
    );
    expect(screen.getAllByRole("button")).toHaveLength(2);
    const bulletin = screen.getByRole("button", { name: "Open Bulletin" });
    const topology = screen.getByRole("button", { name: "Explore Topology" });
    await user.tab();
    expect(bulletin).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(onOpenBulletin).toHaveBeenCalledOnce();
    expect(onExploreTopology).not.toHaveBeenCalled();
    await user.tab();
    expect(topology).toHaveFocus();
    await user.keyboard(" ");
    expect(onOpenBulletin).toHaveBeenCalledOnce();
    expect(onExploreTopology).toHaveBeenCalledOnce();
    expect(screen.getByRole("heading", { name: "Intel" })).toBeVisible();
  });
});
