# Changelog

## v0.1.0-rc.3 — release candidate

### Fixed
- Management status is authoritative for connection authorization; public heartbeat does not prove authenticated connectivity.
- Preserve real HTTP codes, cached values, data age and errors; distinguish malformed HTTP 200 responses from successful management reads.
- Avoid double-counting estimated tokens already included in prompt/completion totals. Validate required usage counters and distinguish missing data from zero.
- Keep selected request details while recent samples rotate; never add pinned records to current sample counts.
- Fix same-attempt filtering, model metric sort order and log cursor rewind handling.

### Improved
- Windows desktop: one-shot local Gateway autostart with cross-process launch guard; persisted autostart and close-to-tray preferences; native notification-area menu and state icon.
- Minimized and tray modes suspend page refresh, independent heartbeat and periodic listener probes; slow management polling and immediate refresh on restore. Explicit service operations continue to completion.
- Unified generated application icon for EXE, window, taskbar and tray. Reuse the already locked Windows system bindings.
- Reuse HTTP connections and repaint after asynchronous reads; coalesce repeated status refreshes with a minimum one-second quiet interval.
- Refresh usage summary, 7-day, 24-hour and annual history independently. Annual history refreshes every five minutes, with month view reusing the latest 30 daily buckets.
- Share immutable status/model snapshots. Reuse adaptive statistic cards in ordinary window layouts.
- Drill down from traffic topology by provider, key and failed attempt; search HTTP codes and error text.
- Open related logs from request detail by exact structured request_id. Compatible with existing Gateway log endpoint; each read scans at most 1,000 returned recent entries, not disk history.

### Compatibility and validation
- No new dependency, database migration or Gateway API requirement. Existing config, keys and data must be preserved.
- Windows x64 standalone portable executable; verify SHA256SUMS.txt. CI builds are candidates, not proof of real deployment.
- Complete the runtime checklist before manual release; no high-DPI-specific acceptance requirement.
- Recent recorded attempts are not definitive end-to-end request completion or exact latency. Missing logs within a returned window do not prove absence of historical logs.

## v0.1.0-rc.2

Previous Windows portable candidate; see the existing GitHub release for its published notes.
