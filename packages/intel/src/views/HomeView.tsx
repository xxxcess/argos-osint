"use client";
import React, { useState } from "react";
import { View, Text, Pressable, StyleSheet } from "react-native";
import { FleetworksMark, glassProps } from "@argos/ui";
import { Globe } from "./desk-ui";
import { intelColors as c, intelRadius, intelType } from "../shell/intel-theme";
import { intelFonts } from "../shell/intel-fonts";

export function HomeView({ onOpen }: { onOpen: () => void }) {
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);

  return (
    <View nativeID="intel-home" style={s.home}>
      <Pressable
        nativeID="intel-home-launcher"
        accessibilityRole="button"
        accessibilityLabel="Open Intel"
        onPress={onOpen}
        onHoverIn={() => setHovered(true)}
        onHoverOut={() => setHovered(false)}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        style={s.launcher}
      >
        {({ pressed }) => (
          <View
            testID="intel-launcher-tile"
            {...glassProps.panel}
            style={[
              s.tile,
              (hovered || focused) && {
                borderColor: c.accentBorder,
                transform: [{ translateY: -2 }],
              },
              pressed && s.pressed,
            ]}
          >
            <View style={s.statusBadge}>
              <View style={s.statusDot} />
              <Text style={s.statusBadgeText}>
                Workstation Connect · Live Relay Ready
              </Text>
            </View>

            <View style={s.markRow}>
              <FleetworksMark size={86} />
              <Globe size={34} />
            </View>

            <Text style={s.title}>Intel Workspace</Text>
            <Text style={s.subtitle}>
              Browse admitted strategic-domain articles, inspect Focus Briefs,
              and explore Brain topology.
            </Text>

            <View
              style={[
                s.primaryCta,
                (hovered || focused) && s.primaryCtaHover,
              ]}
            >
              <Text style={s.primaryCtaText}>▶ Open Bulletin</Text>
            </View>

            <Text style={s.label}>INTEL</Text>
          </View>
        )}
      </Pressable>
    </View>
  );
}

const s = StyleSheet.create({
  home: {
    flex: 1,
    minHeight: 320,
    justifyContent: "center",
    alignItems: "center",
    paddingHorizontal: 16,
    paddingVertical: 16,
  },
  launcher: {
    alignItems: "center",
    justifyContent: "center",
    width: "100%",
    maxWidth: 460,
  },
  tile: {
    width: "100%",
    borderRadius: intelRadius.card,
    borderWidth: 1,
    borderColor: c.border,
    backgroundColor: c.inset,
    paddingHorizontal: 28,
    paddingVertical: 26,
    alignItems: "center",
    gap: 14,
  },
  statusBadge: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 12,
    paddingVertical: 5,
    borderRadius: 999,
    borderWidth: 1,
    borderColor: c.border,
    backgroundColor: "rgba(18, 24, 32, 0.72)",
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
  markRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 14,
    marginVertical: 4,
  },
  title: {
    fontFamily: intelFonts.body,
    fontSize: 26,
    lineHeight: 32,
    fontWeight: "600",
    color: c.text,
    textAlign: "center",
  },
  subtitle: {
    fontFamily: intelFonts.body,
    fontSize: 14,
    lineHeight: 21,
    color: c.dim,
    textAlign: "center",
    maxWidth: 360,
  },
  primaryCta: {
    marginTop: 4,
    paddingHorizontal: 24,
    paddingVertical: 11,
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
  pressed: {
    transform: [{ scale: 0.98 }],
  },
  label: { ...intelType.launcher, fontFamily: intelFonts.body, color: c.dim },
});
