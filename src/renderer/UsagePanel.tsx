import type { Ref } from "react";

import { t, type WidgetLanguage } from "../shared/i18n";
import {
  isUsageTrackAvailable,
  selectCompactQuotaWindow,
  type NormalizedProviderUsage,
  type NormalizedUsageTrack,
} from "../shared/usage";

export interface UsagePanelProps {
  mode: "expanded" | "compact";
  panelRef?: Ref<HTMLElement>;
  providers: NormalizedProviderUsage[];
  language: WidgetLanguage;
  loading: boolean;
  lastUpdatedLabel: string;
  onRefresh?: () => void;
  onOpenSettings?: () => void;
  onOpenExpanded?: () => void;
  onOpenCompact?: () => void;
  onClose?: () => void;
}

export function UsagePanel({
  mode,
  panelRef,
  providers,
  language,
  loading,
  lastUpdatedLabel,
  onRefresh,
  onOpenSettings,
  onOpenExpanded,
  onOpenCompact,
  onClose,
}: UsagePanelProps) {
  if (mode === "compact") {
    return (
      <main className="compact-shell">
        <section className="compact-widget">
          <div className="compact-widget__toolbar drag-region">
            <span className="compact-widget__meta">
              {loading ? t(language, "refreshing") : lastUpdatedLabel}
            </span>
            <div className="compact-widget__toolbar-actions no-drag">
              <button
                className="icon-button icon-button--icon no-drag"
                type="button"
                aria-label={t(language, "openExpandedUsagePanel")}
                onClick={() => {
                  onOpenExpanded?.();
                }}
                title={t(language, "openExpandedUsagePanel")}
              >
                <SwitchExpandedIcon />
              </button>
              <button
                className="icon-button icon-button--icon icon-button--close no-drag"
                type="button"
                aria-label={t(language, "hidePanel")}
                onClick={() => {
                  onClose?.();
                }}
                title={t(language, "hidePanel")}
              >
                <HideIcon />
              </button>
            </div>
          </div>
          <div className="compact-widget__content no-drag">
            <div
              className={`compact-widget__rings${
                providers.length === 1 ? " compact-widget__rings--single" : ""
              }${
                providers.length >= 3 ? " compact-widget__rings--three" : ""
              }`}
            >
              {providers.map((provider) => (
                <article
                  key={provider.provider}
                  className={`compact-provider compact-provider--${provider.health}`}
                >
                  <CompactRing provider={provider} language={language} />
                  <span className="compact-provider__title">
                    <ProviderIcon provider={provider.provider} />
                    <span>{provider.displayName}</span>
                  </span>
                </article>
              ))}
            </div>
          </div>
        </section>
      </main>
    );
  }

  return (
    <main className="app-shell">
      <section ref={panelRef} className="glass-panel expanded-panel">
        <header className="panel-header drag-region">
          <div className="panel-header__meta-group">
            <span className="header-meta">
              {loading ? t(language, "refreshing") : lastUpdatedLabel}
            </span>
            <UsageMark className="panel-header__mark" />
          </div>
          <div className="panel-header__actions no-drag">
            <button
              className="icon-button icon-button--icon no-drag"
              type="button"
              aria-label={t(language, "openCompactUsagePanel")}
              onClick={() => {
                onOpenCompact?.();
              }}
              title={t(language, "openCompactUsagePanel")}
            >
              <SwitchCompactIcon />
            </button>
            <button
              className="icon-button icon-button--icon no-drag"
              type="button"
              aria-label={t(language, "refreshUsage")}
              onClick={() => {
                onRefresh?.();
              }}
              title={t(language, "refreshUsage")}
            >
              <RefreshIcon />
            </button>
            <button
              className="icon-button icon-button--icon no-drag"
              type="button"
              aria-label={t(language, "openSettings")}
              onClick={() => {
                onOpenSettings?.();
              }}
              title={t(language, "openSettings")}
            >
              <SettingsIcon />
            </button>
            <button
              className="icon-button icon-button--icon icon-button--close no-drag"
              type="button"
              aria-label={t(language, "hidePanel")}
              onClick={() => {
                onClose?.();
              }}
              title={t(language, "hidePanel")}
            >
              <HideIcon />
            </button>
          </div>
        </header>

        <section className="expanded-providers">
          {providers.map((provider) => {
            const grouped = Boolean(
              provider.groups && provider.groups.length >= 2,
            );

            return (
              <article
                key={provider.provider}
                className={`provider-block provider-block--${provider.health}`}
              >
                <div className="provider-block__title">
                  <ProviderIcon provider={provider.provider} />
                  <span>{provider.displayName}</span>
                </div>

                {grouped ? (
                  provider.groups!.map((group, groupIndex) => (
                    <div
                      key={`${groupIndex}-${group.label}`}
                      className="provider-group"
                    >
                      <div className="provider-group__label">
                        <span
                          className={`provider-group__dot provider-group__dot--${
                            group.label.toLowerCase().startsWith("gemini")
                              ? "gemini"
                              : "others"
                          }`}
                          aria-hidden="true"
                        />
                        <span>{getExpandedGroupLabel(group.label)}</span>
                      </div>
                      <div className="provider-group__rows">
                        <QuotaRow
                          label={t(language, "fiveHourShort")}
                          track={group.session}
                        />
                        <QuotaRow
                          label={t(language, "weeklyShort")}
                          track={group.weekly}
                        />
                      </div>
                    </div>
                  ))
                ) : (
                  <div className="provider-block__rows">
                    <QuotaRow
                      label={t(language, "fiveHourShort")}
                      track={provider.session}
                    />
                    <QuotaRow
                      label={t(language, "weeklyShort")}
                      track={provider.weekly}
                    />
                  </div>
                )}
              </article>
            );
          })}
        </section>
      </section>
    </main>
  );
}

// reset label 是 normalize 階段格式化好的完整字串（含年份）。expanded 行空間有限，
// 顯示時去掉年份（5h / 週的重置都在近期，年份無資訊量）。三種 dateFormat 的年份
// 位置不同：iso 在開頭、mdy/dmy 在末段，兩條 replace 各自處理。
export function stripYear(label: string): string {
  return label.replace(/^\d{4}[-/]/, "").replace(/[-/]\d{4}(?=\s|$)/, "");
}

function QuotaRow({
  label,
  track,
}: {
  label: string;
  track: NormalizedUsageTrack;
}) {
  const danger = track.level === "danger";
  const warning = track.level === "warning";

  return (
    <div
      className={`quota-row${danger ? " quota-row--danger" : ""}${
        warning ? " quota-row--warning" : ""
      }`}
    >
      <div
        className={`quota-row__fill quota-row__fill--${track.level}`}
        style={{ width: `${clampPercent(track.percent)}%` }}
        aria-hidden="true"
      />
      <div className="quota-row__content">
        <span className="quota-row__label">{label}</span>
        <span className="quota-row__readout">
          {danger ? <AlertIcon /> : warning ? <WarnIcon /> : null}
          <strong className="quota-row__value">
            {Math.round(track.percent)}%
          </strong>
          <span className="quota-row__reset">
            ↻ {stripYear(track.resetLabel)}
          </span>
        </span>
      </div>
    </div>
  );
}

function AlertIcon() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true" className="quota-row__alert">
      <path
        d="M8 2.4 14.4 13.2H1.6z"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.3"
        strokeLinejoin="round"
      />
      <path
        d="M8 6.6v3"
        stroke="currentColor"
        strokeWidth="1.3"
        strokeLinecap="round"
      />
      <circle cx="8" cy="11.3" r="0.85" fill="currentColor" />
    </svg>
  );
}

function WarnIcon() {
  return (
    <svg
      viewBox="0 0 16 16"
      aria-hidden="true"
      className="quota-row__alert quota-row__alert--warn"
    >
      <circle
        cx="8"
        cy="8"
        r="6"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.3"
      />
      <path
        d="M8 5v3.3"
        stroke="currentColor"
        strokeWidth="1.3"
        strokeLinecap="round"
      />
      <circle cx="8" cy="10.7" r="0.85" fill="currentColor" />
    </svg>
  );
}

const RING_CIRCUMFERENCE = 125.664;
const RING_HALF = 62.832;

function CompactRing({
  provider,
  language,
}: {
  provider: NormalizedProviderUsage;
  language: WidgetLanguage;
}) {
  const unavailable = provider.health !== "available";

  if (
    provider.provider === "antigravity" &&
    provider.groups &&
    provider.groups.length >= 2
  ) {
    return (
      <SplitRing
        provider={provider}
        groups={provider.groups}
        language={language}
        unavailable={unavailable}
      />
    );
  }

  // 小面板圓環依可用額度自動選擇 5 小時或每週用量；兩者皆不可用時顯示不可用狀態。
  const selected = unavailable
    ? null
    : selectCompactQuotaWindow(provider.session, provider.weekly, language);
  const isOff = selected === null;
  const value = selected ? selected.track.percent : 0;
  const level = getUsageLevel(value);

  const formatWindowSummary = (
    kind: "session" | "weekly",
    track: NormalizedUsageTrack,
  ) => {
    const shortLabel = t(
      language,
      kind === "session" ? "fiveHourShort" : "weeklyShort",
    );
    const hasReset =
      Boolean(track.resetLabel) &&
      track.resetLabel !== t(language, "unavailable") &&
      track.resetLabel !== t("en", "unavailable") &&
      track.resetLabel !== t("zh-TW", "unavailable");
    return hasReset
      ? `${shortLabel} ${Math.round(track.percent)}% (${track.resetLabel})`
      : `${shortLabel} ${Math.round(track.percent)}%`;
  };

  let title = `${provider.displayName} · ${t(language, "unavailable")}`;
  if (selected) {
    const secondaryKind = selected.kind === "session" ? "weekly" : "session";
    const secondaryTrack =
      selected.kind === "session" ? provider.weekly : provider.session;
    const parts = [formatWindowSummary(selected.kind, selected.track)];
    if (isUsageTrackAvailable(secondaryTrack, language)) {
      parts.push(formatWindowSummary(secondaryKind, secondaryTrack));
    }
    title = `${provider.displayName} · ${parts.join(" · ")}`;
  }

  return (
    <div
      className={`compact-ring${isOff ? " compact-ring--off" : ""}`}
      data-quota-window={selected ? selected.kind : "unavailable"}
      role="img"
      aria-label={
        isOff
          ? `${provider.displayName} ${t(language, "unavailable")}`
          : `${provider.displayName} ${t(
              language,
              selected.kind === "session" ? "fiveHourShort" : "weeklyShort",
            )} ${Math.round(value)}%`
      }
      title={title}
    >
      <svg className="compact-ring__svg" viewBox="0 0 50 50" aria-hidden="true">
        <circle className="compact-ring__track" cx="25" cy="25" r="20" />
        {!isOff && (
          <circle
            className={`compact-ring__fill compact-ring__fill--${level}`}
            cx="25"
            cy="25"
            r="20"
            strokeDasharray={`${
              (RING_CIRCUMFERENCE * clampPercent(value)) / 100
            } ${RING_CIRCUMFERENCE}`}
            transform="rotate(-90 25 25)"
          />
        )}
      </svg>
      <span className="compact-ring__value">
        {isOff ? "—" : `${Math.round(value)}%`}
      </span>
    </div>
  );
}

function SplitRing({
  provider,
  groups,
  language,
  unavailable,
}: {
  provider: NormalizedProviderUsage;
  groups: NonNullable<NormalizedProviderUsage["groups"]>;
  language: WidgetLanguage;
  unavailable: boolean;
}) {
  const gemini =
    groups.find((group) => group.label.toLowerCase().startsWith("gemini")) ??
    groups[0];
  const others = groups.find((group) => group !== gemini) ?? groups[1];
  // 雙環各自優先顯示 5 小時額度，若不可用則自動回退至每週額度。
  const geminiSelected = unavailable
    ? null
    : selectCompactQuotaWindow(gemini.session, gemini.weekly, language);
  const othersSelected = unavailable
    ? null
    : selectCompactQuotaWindow(others.session, others.weekly, language);
  const isOff = unavailable || (!geminiSelected && !othersSelected);
  const geminiValue = geminiSelected ? geminiSelected.track.percent : 0;
  const othersValue = othersSelected ? othersSelected.track.percent : 0;
  const geminiLevel = getUsageLevel(geminiValue);
  const othersLevel = getUsageLevel(othersValue);
  // 用實際比對到的群組名，畸形資料（沒有 gemini 群組時 fallback groups[0]）才不會被誤標成 Gemini/Others。
  const geminiLabel = getExpandedGroupLabel(gemini.label);
  const othersLabel = getExpandedGroupLabel(others.label);

  const formatGroupSummary = (
    groupLabel: string,
    group: NonNullable<NormalizedProviderUsage["groups"]>[number],
    selected: ReturnType<typeof selectCompactQuotaWindow>,
  ) => {
    if (!selected) {
      return `${groupLabel} · ${t(language, "unavailable")}`;
    }
    const parts: string[] = [];
    const pushTrack = (
      kind: "session" | "weekly",
      track: NormalizedUsageTrack,
    ) => {
      const shortLabel = t(
        language,
        kind === "session" ? "fiveHourShort" : "weeklyShort",
      );
      parts.push(`${shortLabel} ${Math.round(track.percent)}%`);
    };
    pushTrack(selected.kind, selected.track);
    const secondaryKind = selected.kind === "session" ? "weekly" : "session";
    const secondaryTrack =
      selected.kind === "session" ? group.weekly : group.session;
    if (isUsageTrackAvailable(secondaryTrack, language)) {
      pushTrack(secondaryKind, secondaryTrack);
    }
    return `${groupLabel} · ${parts.join(" · ")}`;
  };

  const title = isOff
    ? `${provider.displayName} · ${t(language, "unavailable")}`
    : `${provider.displayName}\n${formatGroupSummary(
        geminiLabel,
        gemini,
        geminiSelected,
      )}\n${formatGroupSummary(othersLabel, others, othersSelected)}`;

  return (
    <div
      className={`compact-ring compact-ring--split${
        isOff ? " compact-ring--off" : ""
      }`}
      role="img"
      aria-label={
        isOff
          ? `${provider.displayName} ${t(language, "unavailable")}`
          : `${geminiLabel} ${
              geminiSelected ? `${Math.round(geminiValue)}%` : t(language, "unavailable")
            }, ${othersLabel} ${
              othersSelected ? `${Math.round(othersValue)}%` : t(language, "unavailable")
            }`
      }
      title={title}
    >
      <svg className="compact-ring__svg" viewBox="0 0 50 50" aria-hidden="true">
        <path className="compact-ring__track" d="M25,5 A20,20 0 0 0 25,45" />
        <path className="compact-ring__track" d="M25,5 A20,20 0 0 1 25,45" />
        {geminiSelected && (
          <path
            className={`compact-ring__fill compact-ring__fill--${geminiLevel}`}
            d="M25,5 A20,20 0 0 0 25,45"
            strokeDasharray={`${
              (RING_HALF * clampPercent(geminiValue)) / 100
            } ${RING_HALF}`}
          />
        )}
        {othersSelected && (
          <path
            className={`compact-ring__fill compact-ring__fill--${othersLevel}`}
            d="M25,5 A20,20 0 0 1 25,45"
            strokeDasharray={`${
              (RING_HALF * clampPercent(othersValue)) / 100
            } ${RING_HALF}`}
          />
        )}
        <line
          className="compact-ring__divider"
          x1="25"
          y1="17"
          x2="25"
          y2="33"
        />
      </svg>
      {isOff ? (
        <span className="compact-ring__value">—</span>
      ) : (
        <>
          <span className="compact-ring__value compact-ring__value--gemini">
            {geminiSelected ? Math.round(geminiValue) : "—"}
          </span>
          <span className="compact-ring__value compact-ring__value--others">
            {othersSelected ? Math.round(othersValue) : "—"}
          </span>
        </>
      )}
    </div>
  );
}

function clampPercent(percent: number): number {
  return Math.min(Math.max(percent, 0), 100);
}

function getExpandedGroupLabel(label: string): string {
  if (label === "Gemini Models") {
    return "Gemini";
  }

  return label === "Claude and GPT models" ? "Claude and GPT" : label;
}

function getUsageLevel(percent: number): "normal" | "warning" | "danger" {
  if (percent >= 90) {
    return "danger";
  }

  if (percent >= 75) {
    return "warning";
  }

  return "normal";
}

function RefreshIcon() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true" className="toolbar-icon">
      <path
        d="M12.8 6A5 5 0 1 0 13 8"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.2"
        strokeLinecap="round"
      />
      <path
        d="M10.8 3.1h2.8v2.8"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function SwitchExpandedIcon() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true" className="toolbar-icon">
      <rect
        x="2.2"
        y="3"
        width="11.6"
        height="8.2"
        rx="1.8"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.1"
      />
      <path
        d="M7 12.8h2"
        stroke="currentColor"
        strokeWidth="1.1"
        strokeLinecap="round"
      />
    </svg>
  );
}

function SwitchCompactIcon() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true" className="toolbar-icon">
      <rect
        x="2.4"
        y="4.2"
        width="11.2"
        height="6"
        rx="1.8"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.1"
      />
      <rect x="4.2" y="6" width="3.8" height="2.3" rx="0.8" fill="currentColor" opacity="0.8" />
    </svg>
  );
}

function HideIcon() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true" className="toolbar-icon toolbar-icon--close">
      <path
        d="M4 8.5h8"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.2"
        strokeLinecap="round"
      />
    </svg>
  );
}

function SettingsIcon() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true" className="toolbar-icon">
      <path
        d="M3 4h10M3 8h10M3 12h10"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.1"
        strokeLinecap="round"
      />
      <circle cx="6" cy="4" r="1.35" fill="currentColor" />
      <circle cx="10.2" cy="8" r="1.35" fill="currentColor" />
      <circle cx="7.4" cy="12" r="1.35" fill="currentColor" />
    </svg>
  );
}

function UsageMark({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 64 64" aria-hidden="true" className={className}>
      <circle cx="23" cy="31" r="7.2" fill="currentColor" />
      <circle cx="34" cy="20" r="4.1" fill="currentColor" />
      <circle cx="37" cy="40" r="5.4" fill="currentColor" />
    </svg>
  );
}

function ProviderIcon({
  provider,
}: {
  provider: NormalizedProviderUsage["provider"];
}) {
  if (provider === "claude") {
    return (
      <svg
        viewBox="0 0 24 24"
        aria-hidden="true"
        className="provider-icon provider-icon--claude"
      >
        <path
          d="M4.709 15.955l4.72-2.647.08-.23-.08-.128H9.2l-.79-.048-2.698-.073-2.339-.097-2.266-.122-.571-.121L0 11.784l.055-.352.48-.321.686.06 1.52.103 2.278.158 1.652.097 2.449.255h.389l.055-.157-.134-.098-.103-.097-2.358-1.596-2.552-1.688-1.336-.972-.724-.491-.364-.462-.158-1.008.656-.722.881.06.225.061.893.686 1.908 1.476 2.491 1.833.365.304.145-.103.019-.073-.164-.274-1.355-2.446-1.446-2.49-.644-1.032-.17-.619a2.97 2.97 0 01-.104-.729L6.283.134 6.696 0l.996.134.42.364.62 1.414 1.002 2.229 1.555 3.03.456.898.243.832.091.255h.158V9.01l.128-1.706.237-2.095.23-2.695.08-.76.376-.91.747-.492.584.28.48.685-.067.444-.286 1.851-.559 2.903-.364 1.942h.212l.243-.242.985-1.306 1.652-2.064.73-.82.85-.904.547-.431h1.033l.76 1.129-.34 1.166-1.064 1.347-.881 1.142-1.264 1.7-.79 1.36.073.11.188-.02 2.856-.606 1.543-.28 1.841-.315.833.388.091.395-.328.807-1.969.486-2.309.462-3.439.813-.042.03.049.061 1.549.146.662.036h1.622l3.02.225.79.522.474.638-.079.485-1.215.62-1.64-.389-3.829-.91-1.312-.329h-.182v.11l1.093 1.068 2.006 1.81 2.509 2.33.127.578-.322.455-.34-.049-2.205-1.657-.851-.747-1.926-1.62h-.128v.17l.444.649 2.345 3.521.122 1.08-.17.353-.608.213-.668-.122-1.374-1.925-1.415-2.167-1.143-1.943-.14.08-.674 7.254-.316.37-.729.28-.607-.461-.322-.747.322-1.476.389-1.924.315-1.53.286-1.9.17-.632-.012-.042-.14.018-1.434 1.967-2.18 2.945-1.726 1.845-.414.164-.717-.37.067-.662.401-.589 2.388-3.036 1.44-1.882.93-1.086-.006-.158h-.055L4.132 18.56l-1.13.146-.487-.456.061-.746.231-.243 1.908-1.312-.006.006z"
          fill="currentColor"
          fillRule="nonzero"
        />
      </svg>
    );
  }

  if (provider === "antigravity") {
    return (
      <img
        src="./antigravity-icon.png"
        alt=""
        aria-hidden="true"
        className="provider-icon provider-icon--antigravity"
      />
    );
  }

  return (
    <svg
      viewBox="0 0 24 24"
      aria-hidden="true"
      className="provider-icon provider-icon--codex"
    >
      <path
        fill="currentColor"
        fillRule="evenodd"
        d="M8.086.457a6.105 6.105 0 013.046-.415c1.333.153 2.521.72 3.564 1.7a.117.117 0 00.107.029c1.408-.346 2.762-.224 4.061.366l.063.03.154.076c1.357.703 2.33 1.77 2.918 3.198.278.679.418 1.388.421 2.126a5.655 5.655 0 01-.18 1.631.167.167 0 00.04.155 5.982 5.982 0 011.578 2.891c.385 1.901-.01 3.615-1.183 5.14l-.182.22a6.063 6.063 0 01-2.934 1.851.162.162 0 00-.108.102c-.255.736-.511 1.364-.987 1.992-1.199 1.582-2.962 2.462-4.948 2.451-1.583-.008-2.986-.587-4.21-1.736a.145.145 0 00-.14-.032c-.518.167-1.04.191-1.604.185a5.924 5.924 0 01-2.595-.622 6.058 6.058 0 01-2.146-1.781c-.203-.269-.404-.522-.551-.821a7.74 7.74 0 01-.495-1.283 6.11 6.11 0 01-.017-3.064.166.166 0 00.008-.074.115.115 0 00-.037-.064 5.958 5.958 0 01-1.38-2.202 5.196 5.196 0 01-.333-1.589 6.915 6.915 0 01.188-2.132c.45-1.484 1.309-2.648 2.577-3.493.282-.188.55-.334.802-.438.286-.12.573-.22.861-.304a.129.129 0 00.087-.087A6.016 6.016 0 015.635 2.31C6.315 1.464 7.132.846 8.086.457zm-.804 7.85a.848.848 0 00-1.473.842l1.694 2.965-1.688 2.848a.849.849 0 001.46.864l1.94-3.272a.849.849 0 00.007-.854l-1.94-3.393zm5.446 6.24a.849.849 0 000 1.695h4.848a.849.849 0 000-1.696h-4.848z"
        clipRule="evenodd"
      />
    </svg>
  );
}
