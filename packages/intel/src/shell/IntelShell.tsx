"use client";
import React, {
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import {
  Platform,
  View,
  Text,
  Pressable,
  ScrollView,
  StyleSheet,
  useWindowDimensions,
} from "react-native";
import {
  intelColors as c,
  intelHostPressureColors,
  intelLoadingTints,
  intelNetworkThroughputColor,
  intelRadius,
  intelStatus,
} from "./intel-theme";
import { intelFonts } from "./intel-fonts";
import {
  Button,
  colors,
  FleetworksMark,
  glassProps,
  LoadingState,
  Skeleton,
} from "@argos/ui";
import type { JobState } from "./jobState";

const subscribeHydration = () => () => {};
const clientSnapshot = () => true;
const serverSnapshot = () => false;

export type StatusJob = {
  id: string;
  label: string;
  detail?: string;
  loading?: string;
  state: JobState;
};

export type IntelMetrics = {
  cpuPercent?: number | null;
  memoryPercent?: number | null;
  diskPercent?: number | null;
  networkKBps?: number | null;
  platform?: string | null;
  chipset?: string | null;
};
export type UnsyncedMeta = {
  /** Timestamp (ms since epoch) of the last successful sample or sync. */
  updatedAt?: number;
  /** Brief failure reason for accessible details. */
  reason?: string;
};

function formatSyncTime(updatedAt?: number): string | null {
  if (!updatedAt || !Number.isFinite(updatedAt)) return null;
  return new Date(updatedAt).toLocaleTimeString("en-US");
}

function unsyncedLabel(subject: string, meta?: UnsyncedMeta): string {
  const parts = [`${subject} unsynced`];
  const at = formatSyncTime(meta?.updatedAt);
  if (at) parts.push(`last updated ${at}`);
  if (meta?.reason?.trim()) parts.push(meta.reason.trim());
  return parts.join(" · ");
}

function metric(value: number | null | undefined, suffix: string) {
  return value != null && Number.isFinite(value) && value >= 0
    ? `${Math.round(value)}${suffix}`
    : "—";
}

export function isHostPercentage(
  value: number | null | undefined,
): value is number {
  return typeof value === "number" && value >= 0 && value <= 100;
}

function HostPercentage({
  id,
  label,
  name,
  value,
  unsynced,
}: {
  id: string;
  label: string;
  name: string;
  value: number | null | undefined;
  unsynced: boolean;
}) {
  const measured = isHostPercentage(value);
  const reading = measured ? metric(value, "%") : "—";
  const pressure =
    !measured || unsynced
      ? "unavailable"
      : value >= 95
        ? "critical"
        : value >= 85
          ? "elevated"
          : "normal";
  const description = !measured
    ? "unavailable"
    : unsynced
      ? `${reading}, last reported`
      : `${reading}, ${pressure} pressure`;
  return (
    <Text
      nativeID={id}
      accessibilityLabel={`${name} ${description}`}
      style={s.telemetry}
    >
      {label}{" "}
      <Text style={{ color: intelHostPressureColors[pressure] }}>
        {reading}
      </Text>
    </Text>
  );
}

/** Caller owns metrics and clock; missing telemetry never implies a healthy value. */
export function IntelStatusBar({
  connected,
  activeApp,
  metrics,
  metricsUnsynced,
  connectionUnsynced,
  connectionRetrying = false,
  onRetryConnection,
  backendName,
  clock,
  onHome,
  onIntel,
  job,
  hideConnectionIndicator = false,
}: {
  job?: React.ReactNode;
  hideConnectionIndicator?: boolean;
  connected: boolean;
  activeApp: boolean;
  metrics?: IntelMetrics;
  /** Present when displayed metrics are retained from an earlier sample after a read error. */
  metricsUnsynced?: UnsyncedMeta;
  /** Present when an authorized same-scope connection failed its latest readiness refresh. */
  connectionUnsynced?: UnsyncedMeta;
  connectionRetrying?: boolean;
  onRetryConnection?: () => void;
  /** Operator-chosen backend label; never derived from host OS, chipset or address. */
  backendName?: string | null;
  clock?: string;
  onHome?: () => void;
  onIntel?: () => void;
}) {
  const dimensions = useWindowDimensions();
  // RN Web reads browser dimensions before hydration. The initial tree must
  // instead match the zero-width static export; adapt after hydration commits.
  const hydrated = useSyncExternalStore(
    subscribeHydration,
    clientSnapshot,
    serverSnapshot,
  );
  const width = hydrated ? dimensions.width : 0;
  const wide = width >= 1100;
  const compact = width < 600;
  const navSize = width >= 600 ? 18 : 13;
  const networkValue = metric(metrics?.networkKBps, "");
  const networkAvailable = networkValue !== "—";
  const unsynced = Boolean(metricsUnsynced);
  const serverLabel = backendName?.trim() || "Backend";
  return (
    <View nativeID="intel-status-bar" style={s.bar}>
      <View
        role="group"
        aria-label="Workstation actions"
        style={[s.cluster, s.navCluster, compact && s.compactCluster]}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={serverLabel}
          onPress={onHome}
          disabled={!onHome}
          style={s.home}
        >
          <View
            accessibilityElementsHidden
            importantForAccessibility="no-hide-descendants"
            style={s.server}
          >
            <View style={s.serverUnit}>
              <View style={s.serverLight} />
            </View>
            <View style={s.serverUnit}>
              <View style={s.serverLight} />
            </View>
          </View>
          <Text numberOfLines={1} style={[s.serverName, { fontSize: navSize }]}>
            {serverLabel}
          </Text>
        </Pressable>
        <View style={s.divider} />
        {activeApp ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Bulletin"
            aria-pressed={activeApp}
            onPress={onIntel}
            disabled={!onIntel}
            style={s.app}
          >
            <View style={s.appLabel}>
              <FleetworksMark size={18} />
              <Text
                nativeID="intel-status-app-label"
                style={[s.appText, wide && s.appTextWide]}
              >
                {width < 600 ? "Intel" : "intelligence"}
              </Text>
            </View>
          </Pressable>
        ) : null}
        {compact ? job : null}
      </View>
      <View
        nativeID="intel-status-details"
        role="group"
        aria-label="Backend host"
        style={s.cluster}
      >
        {wide ? (
          <>
            <HostPercentage
              id="intel-status-metric-cpu"
              label="CPU"
              name="CPU"
              value={metrics?.cpuPercent}
              unsynced={unsynced}
            />
            <HostPercentage
              id="intel-status-metric-memory"
              label="MEM"
              name="Memory"
              value={metrics?.memoryPercent}
              unsynced={unsynced}
            />
            <HostPercentage
              id="intel-status-metric-disk"
              label="DSK"
              name="Disk"
              value={metrics?.diskPercent}
              unsynced={unsynced}
            />
            <View
              nativeID="intel-status-metric-network"
              role="group"
              aria-label={`NET ${networkValue}${networkAvailable ? " KB/s" : ""}`}
              style={s.networkMetric}
            >
              <Text numberOfLines={1} style={s.telemetry}>
                NET
              </Text>
              <Text
                numberOfLines={1}
                style={[
                  s.telemetry,
                  {
                    color:
                      networkAvailable && !unsynced
                        ? intelNetworkThroughputColor
                        : c.muted,
                    flexShrink: 0,
                  },
                ]}
              >
                {networkValue}
                {networkAvailable ? " KB/s" : ""}
              </Text>
            </View>
            {metrics && metricsUnsynced ? (
              <Text
                nativeID="intel-status-metrics-unsynced"
                accessibilityLabel={unsyncedLabel(
                  "Host metrics",
                  metricsUnsynced,
                )}
                style={s.unsyncedGlyph}
              >
                ◇
              </Text>
            ) : null}
            <View nativeID="intel-status-metric-divider" style={s.divider} />
          </>
        ) : null}
        {!compact ? job : null}
        {!hideConnectionIndicator ? (
          connected && connectionUnsynced ? (
            <View style={s.unsyncedRow}>
              <Text
                nativeID="intel-status-api"
                accessibilityLabel={unsyncedLabel(
                  "API connection",
                  connectionUnsynced,
                )}
                style={[s.api, { fontSize: navSize, color: c.muted }]}
              >
                ◇
              </Text>
              {onRetryConnection ? (
                <Pressable
                  accessibilityRole="button"
                  accessibilityLabel={
                    connectionRetrying
                      ? "Retrying connection"
                      : "Retry connection"
                  }
                  accessibilityState={{ busy: connectionRetrying }}
                  disabled={connectionRetrying}
                  onPress={onRetryConnection}
                  style={({ pressed }) => [
                    s.retryButton,
                    pressed && { borderColor: c.select },
                    connectionRetrying && { opacity: 0.6 },
                  ]}
                >
                  {connectionRetrying ? (
                    <Skeleton
                      width={34}
                      height={13}
                      tint={intelLoadingTints.search}
                    />
                  ) : (
                    <Text style={s.retryText}>Retry</Text>
                  )}
                </Pressable>
              ) : null}
            </View>
          ) : (
            <Text
              nativeID="intel-status-api"
              accessibilityLabel={connected ? "API connected" : "API offline"}
              style={[
                s.api,
                { fontSize: navSize },
                { color: connected ? c.success : c.danger },
              ]}
            >
              ● {connected ? "API_OK" : "OFFLINE"}
            </Text>
          )
        ) : null}
        {wide ? (
          <Text nativeID="intel-status-clock" style={s.clock}>
            {clock || "—"}
          </Text>
        ) : null}
      </View>
    </View>
  );
}

const rank: Record<JobState, number> = {
  failed: 5,
  stale: 4,
  running: 3,
  queued: 2,
  succeeded: 1,
  idle: 0,
};

export function JobsTrigger({
  jobs,
  open,
  onPress,
  triggerRef,
}: {
  jobs: StatusJob[];
  open: boolean;
  onPress: () => void;
  triggerRef?: React.Ref<React.ComponentRef<typeof Pressable>>;
}) {
  const navSize = useWindowDimensions().width >= 600 ? 18 : 13;
  const lead = jobs.reduce<StatusJob | undefined>((best, job) => {
    if (!best || rank[job.state] > rank[best.state]) return job;
    return best;
  }, undefined);
  const state = lead?.state ?? "idle";
  const tone = intelStatus[state].color;
  return (
    <Pressable
      ref={triggerRef}
      accessibilityRole="button"
      accessibilityLabel="Background jobs"
      aria-controls="intel-jobs-pane"
      accessibilityState={{ expanded: open }}
      aria-expanded={open}
      onPress={onPress}
      style={s.jobTrigger}
    >
      <View
        style={[
          s.jobDot,
          {
            backgroundColor: tone,
            boxShadow: "none",
          },
        ]}
      />
      <Text style={[s.navText, { color: tone, fontSize: navSize }]}>Jobs</Text>
    </Pressable>
  );
}

export function JobsPanel({
  viewJobs,
  briefJobs,
  open,
  onClose,
}: {
  viewJobs: StatusJob[];
  briefJobs: StatusJob[];
  open: boolean;
  onClose: () => void;
}) {
  const [briefOnly, setBriefOnly] = useState(false);
  const closeRef = useRef<React.ComponentRef<typeof Pressable>>(null);
  useEffect(() => {
    if (open) closeRef.current?.focus();
  }, [open]);
  const canFilter = viewJobs.length > 0 && briefJobs.length > 0;
  const filterBrief = canFilter && briefOnly;
  const jobs = filterBrief ? briefJobs : [...viewJobs, ...briefJobs];
  return (
    <View
      nativeID="intel-jobs-pane"
      role="complementary"
      aria-label="Background jobs"
      aria-hidden={!open}
      importantForAccessibility={open ? "auto" : "no-hide-descendants"}
      {...(Platform.OS === "web" && !open ? { inert: true } : {})}
      {...glassProps.overlay}
      pointerEvents={open ? "auto" : "none"}
      style={[s.jobsPanel, Platform.OS !== "web" && !open && s.jobsHidden]}
    >
      <View style={s.jobsHeader}>
        <Text accessibilityRole="header" style={s.jobHeading}>
          Jobs
        </Text>
        <Pressable
          ref={closeRef}
          {...glassProps.control}
          accessibilityRole="button"
          accessibilityLabel="Close background jobs"
          onPress={onClose}
          style={s.closeJobs}
        >
          <Text style={s.jobLabel}>Close</Text>
        </Pressable>
      </View>
      {canFilter ? (
        <View role="group" aria-label="Job scope" style={s.jobFilters}>
          <Button active={!filterBrief} onPress={() => setBriefOnly(false)}>
            All activity
          </Button>
          <Button active={filterBrief} onPress={() => setBriefOnly(true)}>
            Focus Brief
          </Button>
        </View>
      ) : null}
      <ScrollView
        nativeID="intel-jobs-list"
        style={s.jobList}
        contentContainerStyle={s.jobRows}
      >
        {jobs.length === 0 ? (
          <Text style={s.jobDetail}>No background work</Text>
        ) : (
          jobs.map((job) => (
            <View key={job.id} style={s.jobRow}>
              <View
                style={[
                  s.jobDot,
                  { backgroundColor: intelStatus[job.state].color },
                ]}
              />
              <View style={s.jobCopy}>
                <Text style={s.jobLabel}>{job.label}</Text>
                {open && job.loading ? (
                  <LoadingState label={job.loading} compact />
                ) : job.detail ? (
                  <Text style={s.jobDetail}>{job.detail}</Text>
                ) : null}
              </View>
            </View>
          ))
        )}
      </ScrollView>
    </View>
  );
}

export function IntelScrollFab({
  remaining,
  onPress,
}: {
  remaining: number;
  onPress: () => void;
}) {
  if (!Number.isFinite(remaining) || remaining <= 200) return null;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel="Scroll to bottom"
      onPress={onPress}
      style={({ pressed }) => [s.fab, pressed && { borderColor: c.select }]}
    >
      <Text style={s.arrow}>End</Text>
    </Pressable>
  );
}

const s = StyleSheet.create({
  bar: {
    height: 64,
    flexShrink: 0,
    paddingHorizontal: 16,
    backgroundColor: c.panel,
    borderTopWidth: 1,
    borderColor: c.border,
    flexDirection: "row",
    justifyContent: "space-between",
    alignItems: "center",
    gap: 8,
    overflow: "visible",
    zIndex: 8,
  },
  jobTrigger: {
    minHeight: 44,
    paddingHorizontal: 8,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  jobDot: { width: 8, height: 8, borderRadius: 4 },
  jobsPanel: {
    position: "absolute",
    top: 32,
    right: 16,
    bottom: 32,
    width: 300,
    maxWidth: "95%",
    zIndex: 6,
    gap: 12,
    padding: 16,
    borderRadius: intelRadius.shell,
    borderWidth: 1,
    borderColor: c.borderStrong,
    backgroundColor: colors.elevated,
  },
  jobsHidden: { display: "none" },
  jobsHeader: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  jobHeading: {
    fontFamily: intelFonts.mono,
    fontSize: 17,
    fontWeight: "600",
    color: c.text,
  },
  closeJobs: {
    minHeight: 44,
    justifyContent: "center",
    paddingHorizontal: 12,
    borderRadius: intelRadius.control,
    borderWidth: 1,
    borderColor: c.borderStrong,
    backgroundColor: c.panelRaised,
  },
  jobFilters: { flexDirection: "row", flexWrap: "wrap", gap: 8 },
  jobList: { minHeight: 0 },
  jobRows: { gap: 12 },
  jobRow: { flexDirection: "row", alignItems: "flex-start", gap: 8 },
  jobCopy: { flex: 1, minWidth: 0 },
  jobLabel: {
    fontFamily: intelFonts.mono,
    fontSize: 14,
    color: c.text,
  },
  jobDetail: {
    fontFamily: intelFonts.mono,
    fontSize: 13,
    color: c.dim,
  },
  cluster: { flexDirection: "row", alignItems: "center", gap: 16, minWidth: 0 },
  navCluster: { height: "100%", flexShrink: 1 },
  compactCluster: { gap: 4 },
  home: {
    flexShrink: 1,
    minWidth: 40,
    minHeight: 44,
    paddingHorizontal: 8,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  navText: {
    fontFamily: intelFonts.mono,
    fontSize: 13,
    color: c.dim,
  },
  serverName: {
    fontFamily: intelFonts.mono,
    fontSize: 13,
    color: c.dim,
    flexShrink: 1,
    maxWidth: 120,
  },
  server: { gap: 4, width: 28 },
  serverUnit: {
    height: 12,
    borderWidth: 2,
    borderColor: c.accent,
    borderRadius: 3,
    justifyContent: "center",
    paddingLeft: 3,
  },
  serverLight: {
    width: 3,
    height: 3,
    borderRadius: 2,
    backgroundColor: c.accent,
  },
  appLabel: { flexDirection: "row", alignItems: "center", gap: 8 },
  divider: { width: 1, height: 24, backgroundColor: c.borderStrong },
  app: {
    height: "100%",
    justifyContent: "center",
    paddingHorizontal: 12,
    backgroundColor: colors.moltenSurface,
    borderRadius: intelRadius.control,
    borderWidth: 1,
    borderColor: colors.molten,
  },
  appText: {
    fontFamily: intelFonts.mono,
    fontSize: 17,
    fontWeight: "700",
    color: colors.molten,
  },
  appTextWide: { fontSize: 21 },
  telemetry: {
    fontFamily: intelFonts.mono,
    fontSize: 18,
    color: c.dim,
    fontVariant: ["tabular-nums"],
  },
  api: { fontFamily: intelFonts.mono, fontSize: 13, fontWeight: "600" },
  unsyncedGlyph: {
    fontFamily: intelFonts.mono,
    fontSize: 14,
    color: c.muted,
  },
  unsyncedRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  retryButton: {
    minHeight: 36,
    paddingHorizontal: 10,
    borderRadius: 6,
    borderWidth: 1,
    borderColor: c.borderStrong,
    backgroundColor: c.panelRaised,
    justifyContent: "center",
    alignItems: "center",
  },
  retryText: {
    fontFamily: intelFonts.mono,
    fontSize: 13,
    color: c.text,
  },
  networkMetric: { flexDirection: "row", alignItems: "center", gap: 8 },
  clock: {
    fontFamily: intelFonts.mono,
    fontSize: 18,
    color: c.dim,
    fontVariant: ["tabular-nums"],
  },
  fab: {
    position: "absolute",
    bottom: 88,
    alignSelf: "center",
    minWidth: 56,
    height: 40,
    paddingHorizontal: 12,
    borderRadius: 8,
    backgroundColor: c.fab,
    borderWidth: 1,
    borderColor: c.borderStrong,
    alignItems: "center",
    justifyContent: "center",
  },
  arrow: { color: c.text, fontFamily: intelFonts.mono, fontSize: 14 },
});
