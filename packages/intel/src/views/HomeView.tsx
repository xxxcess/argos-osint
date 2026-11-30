"use client";
import React, { useState } from "react";
import { View, Text, Pressable, StyleSheet } from "react-native";
import { FleetworksMark, glassProps } from "@argos/ui";
import { Globe } from "./desk-ui";
import { intelColors as c, intelRadius, intelType } from "../shell/intel-theme";
import { intelFonts } from "../shell/intel-fonts";

export function HomeView({
  onOpen,
  onTopology,
}: {
  onOpen: () => void;
  onTopology?: () => void;
}) {
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const [topoHovered, setTopoHovered] = useState(false);

  return (
    <View nativeID="intel-home" style={s.home}>
      <View style={s.heroStage}>
        <View style={s.heroCopy}>
          <View {...glassProps.control} style={s.statusBadge}>
            <View style={s.statusDot} />
            <Text style={s.statusBadgeText}>
              Workstation Connect Verified · Live Relay Active
            </Text>
          </View>
          <Text accessibilityRole="header" style={s.title}>
            Intel Workspace Ready
          </Text>
          <Text style={s.subtitle}>
            Browse admitted strategic-domain articles, inspect grounded Focus
            Briefs, verify actor dossiers, and explore bounded Brain topology
            neighborhoods.
          </Text>

          <View style={s.ctaRow}>
            <Pressable
              nativeID="intel-home-launcher"
              accessibilityRole="button"
              accessibilityLabel="Open Intel"
              onPress={onOpen}
              onHoverIn={() => setHovered(true)}
              onHoverOut={() => setHovered(false)}
              onFocus={() => setFocused(true)}
              onBlur={() => setFocused(false)}
              style={({ pressed }) => [
                s.primaryCta,
                (hovered || focused) && s.primaryCtaHover,
                pressed && s.pressed,
              ]}
            >
              <Text style={s.primaryCtaText}>▶ Open Bulletin</Text>
            </Pressable>

            {onTopology ? (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel="Open Topology"
                onPress={onTopology}
                onHoverIn={() => setTopoHovered(true)}
                onHoverOut={() => setTopoHovered(false)}
                {...glassProps.control}
                style={({ pressed }) => [
                  s.secondaryCta,
                  topoHovered && s.secondaryCtaHover,
                  pressed && s.pressed,
                ]}
              >
                <Text style={s.secondaryCtaText}>Explore Topology</Text>
              </Pressable>
            ) : null}
          </View>
        </View>

        <View style={s.markStage}>
          <View
            testID="intel-launcher-tile"
            {...glassProps.panel}
            style={[
              s.tile,
              (hovered || focused) && {
                borderColor: c.accentBorder,
                transform: [{ translateY: -2 }],
              },
            ]}
          >
            <FleetworksMark size={116} />
          </View>
          <View style={s.markMeta}>
            <Globe size={18} />
            <Text style={s.label}>INTEL</Text>
          </View>
        </View>
      </View>
    </View>
  );
}

const s = StyleSheet.create({
  home: {
    flex: 1,
    minHeight: 360,
    justifyContent: "center",
    alignItems: "center",
    paddingHorizontal: 32,
    paddingVertical: 28,
  },
  heroStage: {
    width: "100%",
    maxWidth: 1080,
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 40,
  },
  heroCopy: {
    flex: 1,
    minWidth: 280,
    maxWidth: 560,
    gap: 16,
  },
  statusBadge: {
    alignSelf: "flex-start",
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 12,
    paddingVertical: 6,
    borderRadius: 999,
    borderWidth: 1,
    borderColor: c.border,
  },
  statusDot: {
    width: 7,
    height: 7,
    borderRadius: 999,
    backgroundColor: "#23DFA0",
  },
  statusBadgeText: {
    fontFamily: intelFonts.body,
    fontSize: 12,
    lineHeight: 16,
    color: c.dim,
  },
  title: {
    fontFamily: intelFonts.body,
    fontSize: 36,
    lineHeight: 42,
    fontWeight: "600",
    color: c.text,
  },
  subtitle: {
    fontFamily: intelFonts.body,
    fontSize: 15,
    lineHeight: 23,
    color: c.dim,
  },
  ctaRow: {
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    gap: 12,
    marginTop: 6,
  },
  primaryCta: {
    paddingHorizontal: 24,
    paddingVertical: 13,
    borderRadius: 12,
    backgroundColor: "#E5B869",
    borderWidth: 1,
    borderColor: "#F1C84B",
  },
  primaryCtaHover: {
    backgroundColor: "#F1C84B",
  },
  primaryCtaText: {
    fontFamily: intelFonts.body,
    fontSize: 14,
    lineHeight: 20,
    fontWeight: "600",
    color: "#060709",
  },
  secondaryCta: {
    paddingHorizontal: 18,
    paddingVertical: 13,
    borderRadius: 12,
    borderWidth: 1,
    borderColor: c.border,
  },
  secondaryCtaHover: {
    borderColor: c.accentBorder,
  },
  secondaryCtaText: {
    fontFamily: intelFonts.body,
    fontSize: 14,
    lineHeight: 20,
    fontWeight: "500",
    color: c.text,
  },
  pressed: {
    transform: [{ scale: 0.98 }],
  },
  markStage: {
    alignItems: "center",
    gap: 16,
    padding: 4,
  },
  tile: {
    width: 224,
    height: 224,
    borderRadius: intelRadius.card,
    borderWidth: 1,
    borderColor: c.border,
    backgroundColor: c.inset,
    alignItems: "center",
    justifyContent: "center",
  },
  markMeta: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  label: { ...intelType.launcher, fontFamily: intelFonts.body, color: c.text },
});
