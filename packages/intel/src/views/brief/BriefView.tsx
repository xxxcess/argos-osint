"use client";
import { glassProps } from "@argos/ui";
import React from "react";
import { View, Text, useWindowDimensions } from "react-native";
import type { Article, Brief, Seed, BriefStage } from "@argos/api-client";
import { briefStyles as s } from "./briefStyles";
import { BriefSection } from "./BriefSection";
export { BriefSection } from "./BriefSection";
export { RelatedBriefCard } from "./RelatedBriefCard";
import { ConfidenceSection } from "./ConfidenceSection";
import { ActorChips } from "./ActorChips";
import { ClaimList } from "./ClaimList";
import { InferenceList } from "./InferenceList";
import { BriefAction, extractedBriefSeed, topologyTarget } from "./BriefAction";
import { EvidenceGuide } from "../../EvidenceGuide";
import { BriefHeader } from "./BriefHeader";
import type { JobState } from "../../shell/jobState";

// @tag:intel-brief — canonical Brain identities gate read-only navigation.
function lines(value: unknown): string[] {
  if (Array.isArray(value)) return value.flatMap(lines);
  if (typeof value === "string") return value ? [value] : [];
  if (!value || typeof value !== "object") return [];
  const object = value as Record<string, unknown>;
  const own = [
    "text",
    "claim",
    "inference_text",
    "why",
    "verification_needed",
    "interpretation",
    "empty_reason",
  ].flatMap((key) =>
    typeof object[key] === "string" && object[key] ? [String(object[key])] : [],
  );
  return own.length
    ? own
    : Object.entries(object)
        .filter(([key]) =>
          ["claims", "inferences", "leads", "links"].includes(key),
        )
        .flatMap(([, nested]) => lines(nested));
}
export function BriefView({
  article,
  brief,
  pending,
  stages,
  onBack,
  onTopology,
  onActor,
  related,
  operations,
  notices,
  source,
  jobState = "idle",
}: {
  article: Article;
  brief?: Brief;
  pending: boolean;
  stages?: BriefStage[];
  onBack: () => void;
  onActor?: (actor: Brief["actors"][number]) => void;
  onTopology: (seed: Seed, focus?: string) => void;
  related: React.ReactNode;
  operations: React.ReactNode;
  notices: React.ReactNode;
  source: React.ReactNode;
  jobState?: JobState;
}) {
  const { width } = useWindowDimensions();
  const narrow = width < 900;
  const shown = brief?.article || article;
  const loading = pending && !brief;
  const actors = (brief?.actors || []).filter(
    (actor, index, all) =>
      all.findIndex((other) => other.id === actor.id) === index,
  );
  const claims =
    brief?.claims.filter((claim) => claim.classification !== "inference") || [];
  const inferenceText = lines(
    brief?.output?.inferences ??
      brief?.publication?.[2] ??
      brief?.claims
        .filter((claim) => claim.classification === "inference")
        .map((claim) => ({ text: claim.text })),
  );
  const inferences =
    brief?.inferences ??
    inferenceText.map((text, index) => {
      const retained = brief?.claims.find(
        (claim) => claim.classification === "inference" && claim.text === text,
      );
      return {
        id: retained?.id || `display:${index}`,
        text,
        topology_seed: retained?.topology_seed,
      };
    });
  const evidenceReady = !stages?.some(
    (stage) =>
      (stage.operation === "intel_brief_claims" ||
        stage.operation === "intel_brief_inferences") &&
      stage.state !== "completed",
  );
  const extracted = extractedBriefSeed(article);
  const launch = topologyTarget(brief?.topology_seed, extracted);
  const sourceName =
    shown.source_name || shown.source_domain || "Source unavailable";
  return (
    <View {...glassProps.panel} nativeID="intel-brief" style={s.shell}>
      <BriefHeader
        article={shown}
        brief={brief}
        jobState={jobState}
        onBack={onBack}
      />
      <View
        style={{
          flexDirection: narrow ? "column" : "row",
          alignItems: "flex-start",
          minWidth: 0,
        }}
      >
        <View
          nativeID="intel-brief-reader"
          style={[
            s.body,
            { flex: 1, minWidth: 0 },
            narrow && { width: "100%" },
            narrow && s.narrowPadding,
          ]}
        >
          {notices}
          <Text style={[s.lede, narrow && { fontSize: 16, lineHeight: 23 }]}>
            {shown.description || "No description available."}
          </Text>
          <ConfidenceSection
            brief={brief}
            pending={loading}
            claimCount={claims.length}
            inferenceCount={inferences.length}
          />
          {brief && evidenceReady && !brief.body_pending ? (
            <EvidenceGuide
              key={JSON.stringify([
                brief.article.run_id,
                brief.article.id,
                brief.revision,
              ])}
              question="What does this report say, and what is inferred?"
              first={{ label: "Reported claims", count: claims.length }}
              second={{ label: "Inferences", count: inferences.length }}
              explanation="The bar counts entries in this brief. A claim describes what was reported. An inference draws a conclusion from evidence. Check the source before treating either as confirmed. The split does not measure confidence."
            />
          ) : null}
          <ActorChips
            actors={actors}
            pending={
              loading ||
              !!brief?.actors_pending ||
              (actors.length === 0 && !!brief?.actors_body_pending)
            }
            brief={brief}
            onActor={onActor}
          />
          <ClaimList
            stage={stages?.find((s) => s.operation === "intel_brief_claims")}
            claims={claims}
            pending={loading}
            brief={brief}
            extracted={extracted}
            onTopology={onTopology}
          />
          <InferenceList
            stage={stages?.find(
              (s) => s.operation === "intel_brief_inferences",
            )}
            inferences={inferences}
            pending={loading}
            brief={brief}
            extracted={extracted}
            onTopology={onTopology}
          />
        </View>
        <View
          nativeID="intel-context-rail"
          style={{
            // A fixed 340 column for sources, related leads and provenance beside the evidence.
            ...(narrow
              ? { width: "100%" as const }
              : { width: 340, flexShrink: 0 }),
            minWidth: 0,
            padding: 20,
            gap: 20,
          }}
        >
          {operations}
          {source}
          <BriefSection title="CORRELATED INTELLIGENCE REPORTS">
            <Text style={s.micro}>Related leads · not corroboration</Text>
            {related}
          </BriefSection>
        </View>
      </View>
      <View style={[s.foot, narrow && s.narrowPadding]}>
        <Text style={s.micro}>
          Source · {sourceName}
          {shown.author ? ` · ${shown.author}` : ""}
        </Text>
      </View>
      <View style={[s.lower, narrow && s.narrowPadding]}>
        <BriefAction
          variant="cta"
          label="Launch 3D topology"
          disabled={!launch}
          onPress={() => {
            if (launch) onTopology(launch);
          }}
        >
          {launch ? "Topology" : "Indexing"}
        </BriefAction>
      </View>
    </View>
  );
}
