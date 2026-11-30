# Changelog

All notable changes to geoveil-cn0 are documented here.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.0.0/).

---

## [Unreleased]

## [0.5.0] — 2026-11-30

The Doppler check of 0.4.6–0.4.9 (counterfeit signals, their per-epoch C/N0, the real satellite's position,
unhealthy records) and the time integrity check, with this reader fix, make a new minor version.

### Fixed
- RINEX 3 files that list the channel number `X1` (RINEX 3.04, for example Septentrio PolaRx5) were read one
  column off. `X1` has a blank attribute, so the header reader dropped it as too short, while its value stayed
  first in every data line: C1C was read from X1, L1C from C1C, D1C from L1C and S1C from D1C. Such files showed
  a flat 30 dB-Hz C/N0, a quality score near 30, and a Doppler check that was "Not applicable". Two-character
  observation codes are now kept.

## [0.4.9] — 2026-11-30

### Fixed
- The Doppler check no longer misses counterfeits of satellites whose broadcast record is marked
  unhealthy. These records were skipped entirely, so a spoofer that fakes the whole almanac, unhealthy
  satellites included, left those signals untested. They are now judged within a minute of the spells of
  healthy satellites; one that is also off anywhere else has a wrong orbit and is dropped, so a frozen or
  wrong record still causes no false flags. They never shape the epoch medians or the genuine spread.

### Added
- `DopplerSpell.unhealthy_record` (Python: in `result.doppler_spells`) marks these spells.

## [0.4.8] — 2026-11-30

### Added
- `DopplerSpell.real_azimuth_deg` (Python: in `result.doppler_spells`): the real satellite's azimuth at the
  spell's middle epoch, next to its elevation. A spell can now be drawn on a skyplot where the real satellite
  was, including below the horizon, where the satellite has no track of its own.

## [0.4.7] — 2026-11-30

### Added
- Every flagged epoch of a Doppler spell: `DopplerSpell.points` (time, C/N0, Doppler and pseudorange
  offsets), in Python `result.doppler_points`. A counterfeit's C/N0 can now be plotted epoch by epoch; the
  per-satellite C/N0 series leaves these signals out when their real satellite is below the elevation mask.

## [0.4.6] — 2026-11-29

From the 2026 time-purity study (EuroVeil), which ran this test over 28,118 station-days.

### Added
- `result.doppler`: every GPS L1, Galileo E1 and non-GEO BeiDou B1I Doppler is compared with the real
  satellite's (broadcast orbit, header position), epoch median removed. A signal over 100 Hz off (or with
  the real satellite below −1°) whose pseudorange is also over 50 km off did not come from that satellite;
  runs of two or more epochs are reported as spells with their Doppler and range offsets, C/N0 and the real
  satellite's elevation. Epochs where 20 or more satellites are off at once are set aside as station or data
  faults. Files whose Doppler does not fit a static receiver (p95 over 10 Hz), whose date fails the time
  integrity check, or that have no Doppler are reported as not tested. Python: `result.doppler`,
  `result.doppler_spells`.
- `KeplerianEphemeris.health` (SV health, Galileo health bits, BeiDou SatH1). The Doppler check skips
  unhealthy records: in the study they caused a quarter of all false flags (BeiDou C56 alone 32,094).

From the 2026 time-purity study of the spoofed Sulina station (EuroVeil).

### Added
- `result.time_integrity`: flags data dated after its file was written or in the future, tells a GPS
  week rollover (k × 1024 weeks: genuine signals, wrong receiver week) from a false time source, and counts
  backward and repeated epochs, gaps, event records and power-failure flags. Reads `PGM / RUN BY / DATE`.
- `result.nav_records_dropped` and `NavigationData.dropped_gps_records`.

### Fixed
- GPS navigation records with all nine perturbation terms zero are dropped. Merged BRDC files carried
  them in 2025–2026 (35 % of BKG's merged GPS records on 1 January 2026), up to 53,000 km off or with the
  clock zeroed, and they corrupted skyplots, visibility and the spoofing check.

## [0.4.4] — 2026-11-27

The 0.4.3 fixes below, published. 0.4.3 was tagged but never reached PyPI: its wheel build
failed because GitHub's Ubuntu 26.04 runners have no Python 3.9.

### Changed
- Linux wheels are built on Ubuntu 24.04.

## [0.4.3] — 2026-11-27 (not on PyPI)

### Fixed
- BeiDou GEO satellites (C01–C05, C59 onwards) use the BDS ICD transformation; they were ~3,700 km off.
- BeiDou orbits use BeiDou time (GPS time − 14 s) for toe; MEO and IGSO satellites were ~44 km along track.
- A GLONASS record is now picked within 4 h and propagated up to 4 h (was 1 h and 2 h), so satellites no
  longer drop out when a merged daily BRDC file runs about an hour behind.

## [0.4.2] — 2026-09-29

Documentation release; the library code is unchanged from 0.4.1.

### Changed
- README shows real geoveil-cn0 output (BOR1 CN0 skyplot and 24 h
  timeline, CN0 by elevation per constellation, BUCU quality score)
  instead of illustrations. Image links are pinned to the release tag so
  the PyPI page keeps rendering them.
- The publish job reports to the `pypi` environment again.

## [0.4.1] — 2026-09-29

### Fixed
- **No more panics on non-ASCII or binary input.** Observation and navigation
  files were decoded lossily and then sliced at fixed byte columns, so a
  multi-byte character in a header field (agency or observer names) or a
  compressed file passed by mistake raised a Rust panic (`PanicException`),
  which `except Exception` does not catch. Non-ASCII bytes are now mapped to
  `?` before parsing; a compressed file gives a normal `ValueError`.
- **One quality score.** `score` and `quality_grade` came from an older
  three-component score and could disagree with `quality_score` (for example
  76 "C - Fair" next to grade "F"). All three now report the documented
  five-component score.

### Documentation
- README quick start matches the real API (`AnalysisConfig`,
  `analyze_file`, `quality_score.overall`); quality weights, configuration
  and result tables corrected; supported formats list only what the library
  reads (plain RINEX 2/3/4 and navigation files); measured timings replace
  the old performance table.

## [0.4.0] — 2026-09-29

### Changed
- **License changed from MIT to PolyForm Noncommercial 1.0.0** with an
  attribution term. Non-commercial use remains free with credit; commercial
  use now requires a separate license. Releases up to and including 0.3.9
  remain available under MIT.
- No code changes; the minor version marks the license change.

## [0.3.9] — 2026-07-03

### Changed
- **Release the GIL during analysis**: `CN0Analyzer.analyze_file()` and
  `CN0Analyzer.analyze_with_nav()` now run their pure-Rust cores (RINEX
  parsing, navigation parsing, CN0 analysis, visibility assessment) with the
  Python GIL released. Callers using thread pools — such as the GeoVeil
  batch worker — get true multi-core parallelism; previously N worker
  threads processed files effectively serially.

---

## [0.3.8] — 2026-06-15

### Fixed
- **Systematic spoofing false positives on clean reference stations** (`types.rs`):
  `to_gps_time()` used the Julian Date formula which returns noon-based JD, but
  compared it against `gps_epoch_jd = 2444244.5` (midnight-based). This caused a
  systematic +43200 s (12 h) error in GPS Time of Week, making all Keplerian
  satellite positions wildly wrong. Result: every BRDC-nav analysis flagged
  ~60% of observed satellites as "unexpected", triggering `spoofing_detected=True`
  on all clean data. Fix: subtract 0.5 from the JD before computing elapsed days
  (`let jd = self.julian_date() - 0.5;`). GLONASS was unaffected (uses
  `diff_seconds()` which cancels the bias). After fix: unexpected ratio drops from
  ~63% to ~8% on ROMPOS reference stations; `confirmation_rate` rises from ~33%
  to ~85%.

### Changed
- **Spoofing detector now requires corroboration** (`python.rs`): primary threshold
  alone (unexpected ratio > 40%, count > 8) no longer fires; detection also requires
  either a sustained anomaly event (>300 s) or an overwhelming ratio (>60%).
  Eliminates residual false positives from short noise bursts while preserving true
  detection sensitivity.

### Added
- `spoofing_unexpected_threshold` and `spoofing_min_unexpected_count` fields on
  `AnalysisConfig` and `AnalysisResult`, allowing per-deployment tuning of
  the spoofing detection sensitivity.

---


## [0.3.7] — 2026-05-18

### Fixed
- **Panic on empty satellite ID** (`cn0.rs:180`): `sat_id[1..]` panicked with
  *"byte index 1 is out of bounds"* on RINEX observation records containing an
  empty satellite identifier string (e.g. malformed RINEX 2 files from certain
  TPS/Topcon receivers). Replaced with `sat_id.get(1..).unwrap_or("")` which is
  bounds-safe and treats such records as PRN 0 (skipped).

### Added
- Source distribution (sdist) now published to PyPI — enables piwheels ARM builds
  and `pip install geoveil-cn0` from source on unsupported platforms.

---

## [0.3.6] — 2026-04-26

### Changed
- manylinux2014 compatibility: switched to `manylinux: auto` in CI to produce
  broader-compatible Linux wheels (previously required glibc ≥ 2.28).

### Fixed
- Build failure on Python 3.12 due to deprecated PyO3 ABI flags.

---

## [0.3.5] — 2026-01-20

### Added
- `get_skyplot_data()` now returns per-satellite azimuth/elevation tracks parsed
  directly from BRDC/SP3 ephemeris; no longer requires SP3 for skyplot generation.
- Hatanaka compressed RINEX (`.crx`, `.YYd`) decompression support.
- `lock_integrity_score` quality sub-component replacing the deprecated
  `lock_loss_score`.

### Fixed
- Spoofing false-positive rate reduced on high-quality geodetic receivers
  (Leica, Trimble) with naturally tight CN0 distributions.

---

## [0.3.4] — 2026-01-19

### Added
- BeiDou (C) constellation full support: B1I, B2I, B3I signals.
- QZSS (J) and NavIC/IRNSS (I) constellation parsing.
- `diversity` quality component measuring multi-constellation coverage.

---

## [0.3.3] — 2026-01-19

### Added
- SP3 precise orbit support for elevation computation (fallback to BRDC).
- `get_timeseries_data()` returns time-binned CN0, satellite count, and timestamp arrays.

### Changed
- Quality score rebalanced: CN0 weight 35%, Availability 20%, Continuity 20%,
  Stability 15%, Diversity 10%.

---

## [0.3.2] — 2026-01-19

### Added
- Initial multi-GNSS support: GPS (G), GLONASS (R), Galileo (E).
- Jamming, spoofing, and interference detection.
- RINEX 2.x, 3.x, 4.x observation file parsing.
- BRDC broadcast ephemeris parsing for azimuth/elevation computation.
- Anomaly detection with configurable sensitivity threshold.
- `to_json()` full result serialization.
- PyO3 Python bindings with zero-copy result access.
