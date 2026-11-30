"use client";
import React, { useState } from "react";
import { View, Text, Pressable, StyleSheet } from "react-native";
import {
  FleetworksMark,
  RockTexture,
  actionIntents,
  glassProps,
  textureOpacity,
} from "@argos/ui";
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
            <View style={s.markRow}>
              <FleetworksMark size={80} />
              <Globe size={30} />
            </View>

            <Text style={s.title}>Intel</Text>
            <Text style={s.subtitle}>
              Bulletin, Focus Briefs, and Brain topology.
            </Text>

            <View
              style={[
                s.primaryCta,
                (hovered || focused) && !pressed && s.primaryCtaHover,
                pressed && s.primaryCtaPressed,
              ]}
            >
              <RockTexture
                opacity={
                  pressed
                    ? textureOpacity.pressed
                    : hovered || focused
                      ? textureOpacity.hover
                      : textureOpacity.rest
                }
              />
              <Text style={s.primaryCtaText}>Open Bulletin</Text>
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
    position: "relative",
    overflow: "hidden",
    marginTop: 4,
    paddingHorizontal: 22,
    paddingVertical: 10,
    borderRadius: 10,
    backgroundColor: actionIntents.submit.rest,
    borderWidth: 1,
    borderColor: "rgba(36, 220, 227, 0.45)",
    boxShadow:
      "inset 0 1px 0 var(--fleetworks-specular-rim, rgba(213, 220, 229, 0.2))",
  },
  primaryCtaHover: {
    backgroundColor: actionIntents.submit.hover,
    borderColor: "rgba(36, 220, 227, 0.72)",
  },
  primaryCtaPressed: {
    backgroundColor: actionIntents.submit.pressed,
    borderColor: "rgba(36, 220, 227, 0.6)",
  },
  primaryCtaText: {
    fontFamily: intelFonts.body,
    fontSize: 13,
    lineHeight: 18,
    fontWeight: "500",
    color: c.text,
  },
  pressed: {
    transform: [{ scale: 0.98 }],
  },
  label: { ...intelType.launcher, fontFamily: intelFonts.body, color: c.dim },
});
