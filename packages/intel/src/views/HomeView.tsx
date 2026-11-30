"use client";
import React from "react";
import { View, Text, Pressable, StyleSheet } from "react-native";
import {
  colors,
  FleetworksMark,
  RockTexture,
  glassProps,
  textureOpacity,
} from "@argos/ui";
import { Globe } from "./desk-ui";
import { intelColors as c, intelRadius } from "../shell/intel-theme";
import { intelFonts } from "../shell/intel-fonts";

export function HomeView({
  onOpenBulletin,
  onExploreTopology,
}: {
  onOpenBulletin: () => void;
  onExploreTopology: () => void;
}) {
  return (
    <View nativeID="intel-home" style={s.home}>
      <View nativeID="intel-home-launcher" style={s.launcher}>
        <View
          testID="intel-launcher-tile"
          {...glassProps.panel}
          aria-hidden
          pointerEvents="none"
          style={s.tile}
        />
        <View style={s.markRow}>
          <FleetworksMark size={80} />
          <Globe size={30} />
        </View>
        <Text accessibilityRole="header" style={s.title}>
          Intel
        </Text>
        <Text style={s.subtitle}>
          Bulletin, Focus Briefs, and Brain topology.
        </Text>
        <View style={s.actions}>
          <LauncherAction
            label="Open Bulletin"
            onPress={onOpenBulletin}
            primary
          />
          <LauncherAction
            label="Explore Topology"
            onPress={onExploreTopology}
          />
        </View>
      </View>
    </View>
  );
}

function LauncherAction({
  label,
  onPress,
  primary = false,
}: {
  label: string;
  onPress: () => void;
  primary?: boolean;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      onPress={onPress}
      {...(!primary && glassProps.control)}
      style={({ pressed }) => [
        s.action,
        primary && s.primary,
        pressed && (primary ? s.primaryPressed : s.secondaryPressed),
      ]}
    >
      {({ pressed }) => (
        <>
          {primary ? (
            <RockTexture
              opacity={pressed ? textureOpacity.pressed : textureOpacity.rest}
            />
          ) : null}
          <Text
            {...{ dataSet: { launcherPressed: String(pressed) } }}
            style={[s.actionText, primary && s.primaryText]}
          >
            {label}
          </Text>
        </>
      )}
    </Pressable>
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
    width: "100%",
    maxWidth: 460,
    paddingHorizontal: 24,
    paddingVertical: 26,
    gap: 14,
  },
  tile: {
    ...StyleSheet.absoluteFillObject,
    borderRadius: intelRadius.card,
    borderWidth: 1,
    borderColor: c.borderStrong,
    backgroundColor: c.panel,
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
  actions: {
    flexDirection: "row",
    flexWrap: "wrap",
    justifyContent: "center",
    alignItems: "center",
    gap: 8,
    marginTop: 4,
  },
  action: {
    justifyContent: "center",
    alignItems: "center",
    minHeight: 44,
    paddingHorizontal: 16,
    paddingVertical: 10,
    borderRadius: intelRadius.control,
    borderWidth: 1,
    borderColor: c.borderStrong,
    backgroundColor: c.panelRaised,
  },
  primary: {
    overflow: "hidden",
    backgroundColor: colors.moltenSurface,
    borderColor: colors.molten,
    boxShadow: "inset 0 1px 0 var(--fleetworks-specular-rim)",
  },
  primaryPressed: { backgroundColor: c.bg },
  secondaryPressed: { borderColor: c.select },
  actionText: {
    fontFamily: intelFonts.body,
    fontSize: 13,
    lineHeight: 18,
    fontWeight: "600",
    color: c.text,
    textAlign: "center",
  },
  primaryText: { color: colors.molten },
});
