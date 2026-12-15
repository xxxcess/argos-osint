"use client";
import React, { useState } from "react";
import { Pressable, StyleSheet, Text, View } from "react-native";
import { colors, fonts } from "@argos/ui";

/** A local reading aid. Its two parts must describe the same population. */
export function EvidenceGuide({
  question,
  first,
  second,
  explanation,
}: {
  question: string;
  first: { label: string; count: number };
  second: { label: string; count: number };
  explanation: string;
}) {
  const [expanded, setExpanded] = useState(false);
  const total = first.count + second.count;
  if (
    !Number.isSafeInteger(total) ||
    total <= 0 ||
    !Number.isSafeInteger(first.count) ||
    first.count < 0 ||
    !Number.isSafeInteger(second.count) ||
    second.count < 0
  )
    return null;

  return (
    <View style={s.guide}>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={question}
        accessibilityState={{ expanded }}
        aria-expanded={expanded}
        onPress={() => setExpanded((open) => !open)}
        style={s.question}
      >
        <Text style={s.title}>{question}</Text>
        <Text style={s.title}>{expanded ? "−" : "+"}</Text>
      </Pressable>
      <View aria-hidden style={s.track}>
        <View
          style={{
            width: `${(first.count / total) * 100}%`,
            height: "100%",
            backgroundColor: colors.accent,
          }}
        />
      </View>
      <View style={s.labels}>
        <Text style={s.label}>{first.label} · {first.count}</Text>
        <Text style={s.label}>{second.label} · {second.count}</Text>
      </View>
      {expanded ? <Text style={s.explanation}>{explanation}</Text> : null}
    </View>
  );
}

const s = StyleSheet.create({
  guide: { gap: 6, minWidth: 0 },
  question: {
    minHeight: 36,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  title: { color: colors.accent, fontSize: 14, flexShrink: 1 },
  track: {
    backgroundColor: colors.molten,
    height: 8,
    borderRadius: 4,
    overflow: "hidden",
  },
  labels: {
    flexDirection: "row",
    flexWrap: "wrap",
    justifyContent: "space-between",
    gap: 6,
  },
  label: { color: colors.text, fontFamily: fonts.mono, fontSize: 12 },
  explanation: { color: colors.dim, lineHeight: 20, fontSize: 14 },
});
