# Windows portable manual update channels

Pick a channel under Settings, then click Check for updates. Changing the
channel does not access the network. Existing Experimental selections migrate
to Preview so the current RC packages stay discoverable. Test is opt-in.

| Channel | Published release tag examples | GitHub pre-release |
| --- | --- | --- |
| Stable | `v0.1.0` | No |
| Preview | `v0.1.0-rc.2`, `v0.1.0-preview.1` | Yes |
| Test | `v0.1.0-test.2026121101` | Yes |

A GitHub Actions artifact, tag alone, or draft release does not appear in the
updater. For an approved test distribution, publish an immutable, uniquely
numbered pre-release with the CI-verified `fag-console.exe` under that exact
name. Verify the anonymous Releases response contains the expected asset and
its SHA-256 digest. Do not replace an existing tag or promote test builds to
Latest. The Core package rules and manual Core replacement are unchanged.
Downloading/verifying an update does not install it; Console installation
still requires explicit confirmation. This does not enable background checking.
