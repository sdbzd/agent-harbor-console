# RC3 Windows release checklist

Use an isolated copy of the existing Gateway and configuration, or a safe maintenance window. Never upload actual tokens, keys, configuration, raw request bodies or unsanitized logs.

## Automated gate

- [ ] Latest exact commit passes cargo check/test --locked --all-targets and release build on Windows.
- [ ] Download CI portable artifact and verify SHA256SUMS.txt.
- [ ] Maintainer confirms MIT copyright holder and adds the full LICENSE text.

## Actual runtime gate (not satisfied by CI)

- [ ] Open the candidate on normal Windows desktop; dashboard, models, key list, logs and trace work.
- [ ] Verify EXE/Explorer icon, window and taskbar icon, and notification-area icon; verify all tray states and localized menu items.
- [ ] With Gateway stopped, start two Console instances concurrently; only one should launch the listener. Confirm already-running, occupied-port, bad-auth, missing-config and --no-autostart behavior.
- [ ] Minimize, close to tray, restore by double-click and menu, then explicitly exit Console. Gateway remains running; disabling close-to-tray makes X exit. Confirm fallback if the native tray cannot initialize.
- [ ] Restart Explorer in an isolated desktop session and verify the tray icon is recreated. Test tray start/stop/restart only in a safe environment.
- [ ] Observe idle foreground, minimized, and tray states separately; compare network counts, CPU, GPU (Task Manager GPU engine), threads and memory. No business page fetches or periodic listener probes while hidden; one admin check per 30s/60s excluding an in-flight request or explicit operation.
- [ ] Start a Playground stream, hide the window, confirm response completion and persistence, then restore. Check delayed background operation results on restore.
- [ ] Start with Gateway offline; start it and verify notice auto-closes only after authenticated management success.
- [ ] Stop/restart Gateway in a safe test environment; verify recovery, fresh data and log cursor reset.
- [ ] Test incorrect management authentication in an isolated environment; public heartbeat must not close the notice.
- [ ] Confirm manual refresh and rapid refresh clicks do not freeze UI or grow worker count continuously.
- [ ] Compare usage summary and model distribution with Gateway responses; verify annual/month/week heatmap selection and independent refresh errors.
- [ ] From a trace, open related logs; verify exact request_id, no substring false positives, and documented bounded scan behavior.
- [ ] Run a representative 24-hour session; capture Console CPU, private memory, working set, threads, handles, and TCP connection counts. Record baseline and end values; investigate sustained growth rather than declaring arbitrary limits passed.
- [ ] Review console-connection.log after redacting sensitive information; record observed disconnect/recovery and Gateway version.

## Resource sampling

Find the candidate process ID in Task Manager. In a PowerShell window:

```powershell
.\scripts\observe-console.ps1 -ProcessId 1234 -Hours 24 -IntervalSeconds 60 -OutputPath .\console-observation.csv
```

This samples an existing process, does not start/stop Gateway or read credentials, and stops if the process exits or its ID is reused. Record real actions separately; the CSV does not prove correctness or responsiveness by itself.

## Publish

Only after the gates are satisfied, merge the reviewed PR into main. Manually dispatch the Windows candidate release workflow on main, confirming runtime_verified. It builds/tests that exact commit, requires LICENSE/CHANGELOG/README, verifies checksum and refuses to overwrite an existing tag. Keep RC2 available for rollback. Replace only the EXE; preserve configuration and data.
