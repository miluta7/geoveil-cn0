//! Signals that do not come from the real satellite, found by their Doppler.
//!
//! A counterfeit or relayed signal carries the Doppler of the scenario it was made for, not the
//! Doppler the real satellite shows at this station. Each epoch, the measured Doppler is compared
//! with the real satellite's (broadcast orbit, header position) and the epoch median is removed
//! (the receiver's clock drift, common to all satellites). An observation is flagged when it is
//! over 100 Hz off (or the real satellite is below -1 deg) and its pseudorange is over 50 km off.
//! Genuine signals fit to 0.15 Hz median, 0.6 Hz p95. Method, thresholds and the two guards
//! (unhealthy records kept out of the test; 20 or more satellites off at once set aside as a station
//! or data fault) are those of the 2026 EuroVeil time-purity study, 28,118 station-days.
//!
//! A satellite whose broadcast record is marked unhealthy may have a wrong orbit (BeiDou C56 alone
//! gave 32,094 false flags in the study), so it never shapes the epoch medians or the genuine spread.
//! It is judged only next to the spells of healthy satellites, within a minute of them: a spoofer that
//! fakes a whole sky also fakes the satellites the almanac marks unhealthy. One that is also off
//! anywhere else has a wrong orbit, not a counterfeit, and is dropped.
//!
//! Blind spots: a signal within 100 Hz of the real Doppler (a capture starts there), a counterfeit
//! made for this station's own position, epochs with fewer than 5 satellites, files without Doppler.

use crate::navigation::{bds_geo, calculate_azel, compute_satellite_position, keplerian_record, NavigationData};
use crate::types::*;
use crate::{OMEGA_EARTH, SPEED_OF_LIGHT as C};
use std::collections::HashMap;

const DOPPLER_HZ: f64 = 100.0;
const RANGE_M: f64 = 50_000.0;
const BELOW_HORIZON_DEG: f64 = -1.0;
/// The epoch median needs enough genuine satellites to stand on
const MIN_SATS: usize = 5;
/// A fault window starts at an epoch with this many satellites flagged and grows over epochs
/// within a minute that have `EDGE` or more (the most under a real capture in the study was 15)
const WHOLE_SKY: usize = 20;
const EDGE: usize = 10;
const WINDOW_S: f64 = 60.0;
/// Flags of one satellite further apart than this start a new spell
const SPELL_GAP_S: f64 = 300.0;
/// Above this the Doppler does not fit a static receiver at the header position
const STATIC_P95_HZ: f64 = 10.0;

/// Tested signal per system: band (second character of the RINEX code) and carrier frequency
fn band(sys: char) -> Option<(u8, f64)> {
    match sys {
        'G' | 'E' => Some((b'1', 1575.42e6)),
        'C' => Some((b'2', 1561.098e6)), // B1I
        _ => None,
    }
}

/// First observation code of `kind` (D, S, C) on `band` for `sys`, e.g. D1C
fn code(obs: &RinexObsData, sys: char, kind: u8, band: u8) -> Option<String> {
    obs.obs_types.get(&sys.to_string())?.iter()
        .find(|t| t.as_bytes().first() == Some(&kind) && t.as_bytes().get(1) == Some(&band))
        .cloned()
}

fn shift(e: &Epoch, s: f64) -> Epoch {
    Epoch { second: e.second + s, ..*e }
}

fn dist(a: &Ecef, b: &Ecef) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)).sqrt()
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

/// Pseudorange minus the real satellite's range (light time, Earth rotation, satellite clock)
fn range_residual(nav: &NavigationData, sat: &str, t: &Epoch, af: (f64, f64, Epoch), p: f64, rx: &Ecef) -> Option<f64> {
    let tau = p / C;
    let tx = shift(t, -tau);
    let s = compute_satellite_position(nav, sat, &tx)?;
    let (sa, ca) = (OMEGA_EARTH * tau).sin_cos();
    let s = Ecef::new(s.x * ca + s.y * sa, -s.x * sa + s.y * ca, s.z);
    Some(p - dist(&s, rx) + C * (af.0 + af.1 * tx.diff_seconds(&af.2)))
}

struct Seen { sat: String, az: f64, el: f64, cn0: Option<f64>, hz: f64, pr: Option<f64> }
struct Flag { t: f64, iso: String, sat: String, hz: f64, pr_km: f64, cn0: Option<f64>, az: f64, el: f64 }

/// Compare every GPS, Galileo and non-GEO BeiDou Doppler of `obs` with the real satellite
pub fn assess(obs: &RinexObsData, nav: &NavigationData, time: &TimeIntegrity) -> DopplerCheck {
    let not = |why: &str| DopplerCheck { verdict: format!("Not tested: {why}"), ..Default::default() };
    if time.implausible_date {
        return not("the date is not trusted (time integrity)");
    }
    let Some(rx) = obs.approx_position.filter(|p| (p.x * p.x + p.y * p.y + p.z * p.z).sqrt() > 6.0e6) else {
        return not("no approximate position in the header");
    };
    // system -> (Doppler, C/N0, pseudorange codes, carrier frequency)
    let cols: HashMap<char, (String, Option<String>, Option<String>, f64)> = ['G', 'E', 'C'].into_iter()
        .filter_map(|s| {
            let (b, f) = band(s)?;
            Some((s, (code(obs, s, b'D', b)?, code(obs, s, b'S', b), code(obs, s, b'C', b), f)))
        })
        .collect();
    if cols.is_empty() {
        return not("no Doppler observations");
    }
    let Some(t0) = obs.epochs.first().map(|e| e.epoch) else { return not("no epochs") };

    let (mut tested, mut flags, mut spread, mut sick_flags) = (0, Vec::new(), Vec::new(), Vec::new());
    for ep in &obs.epochs {
        let (mut row, mut sick) = (Vec::new(), Vec::new());
        for (sat, so) in &ep.observations {
            let sys = sat.chars().next().unwrap_or(' ');
            let Some((dc, sc, cc, f)) = cols.get(&sys) else { continue };
            let Some(d) = so.values.get(dc) else { continue };
            if sys == 'C' && bds_geo(sat) {
                continue;
            }
            let Some(rec) = keplerian_record(nav, sat, &ep.epoch) else { continue };
            let af = (rec.af0, rec.af1, rec.toc);
            let (Some(s0), Some(s1)) = (compute_satellite_position(nav, sat, &ep.epoch),
                                        compute_satellite_position(nav, sat, &shift(&ep.epoch, 1.0))) else { continue };
            let predicted = -(dist(&s1, &rx) - dist(&s0, &rx)) * f / C;
            let (az, el) = calculate_azel(&rx, &s0);
            // an unhealthy record may be frozen or wrong: kept apart, see the module note
            (if rec.health == 0.0 { &mut row } else { &mut sick }).push(Seen {
                sat: sat.clone(),
                az,
                el,
                cn0: sc.as_ref().and_then(|c| so.values.get(c)).map(|v| v.value),
                hz: d.value - predicted,
                pr: cc.as_ref().and_then(|c| so.values.get(c))
                    .and_then(|p| range_residual(nav, sat, &ep.epoch, af, p.value, &rx)),
            });
        }
        if row.len() < MIN_SATS {
            continue;
        }
        tested += row.len();
        let high: Vec<f64> = row.iter().filter(|o| o.el > 10.0).map(|o| o.hz).collect();
        let med = if high.len() >= 4 { median(high) } else { median(row.iter().map(|o| o.hz).collect()) };
        let prs: Vec<f64> = row.iter().filter_map(|o| o.pr).collect();
        let pm = (!prs.is_empty()).then(|| median(prs));
        let (t, iso) = (ep.epoch.diff_seconds(&t0), ep.epoch.to_iso_string());
        for (healthy, o) in row.into_iter().map(|o| (true, o)).chain(sick.into_iter().map(|o| (false, o))) {
            let hz = o.hz - med;
            let pr = o.pr.zip(pm).map(|(p, m)| p - m);
            if (hz.abs() > DOPPLER_HZ || o.el < BELOW_HORIZON_DEG) && pr.is_some_and(|r| r.abs() > RANGE_M) {
                let f = Flag { t, iso: iso.clone(), sat: o.sat, hz, pr_km: pr.unwrap_or(0.0) / 1000.0, cn0: o.cn0, az: o.az, el: o.el };
                if healthy { flags.push(f) } else { sick_flags.push(f) }
            } else if healthy {
                spread.push(hz.abs());
            }
        }
    }
    if tested == 0 {
        return not("no epoch with 5 or more satellites that have Doppler and a healthy orbit record");
    }

    let mut out = DopplerCheck { tested, applicable: true, ..Default::default() };
    spread.sort_by(|a, b| a.total_cmp(b));
    if !spread.is_empty() {
        out.spread_median_hz = spread[spread.len() / 2];
        out.spread_p95_hz = spread[(spread.len() * 95 / 100).min(spread.len() - 1)];
    }
    if out.spread_p95_hz > STATIC_P95_HZ {
        out.applicable = false;
        out.verdict = format!("Not applicable: the Doppler does not fit a static receiver at the header position \
            (spread p95 {:.1} Hz): a moving receiver, a wrong position or a reversed Doppler sign", out.spread_p95_hz);
        return out;
    }

    // fault windows: the whole sky off at once
    let mut per_epoch: Vec<(f64, String, usize)> = Vec::new();
    for f in &flags {
        match per_epoch.last_mut() {
            Some(e) if e.0 == f.t => e.2 += 1,
            _ => per_epoch.push((f.t, f.iso.clone(), 1)),
        }
    }
    let mut sky: Vec<bool> = per_epoch.iter().map(|e| e.2 >= WHOLE_SKY).collect();
    loop {
        let add: Vec<usize> = (0..per_epoch.len())
            .filter(|&i| !sky[i] && per_epoch[i].2 >= EDGE
                && (0..per_epoch.len()).any(|j| sky[j] && (per_epoch[i].0 - per_epoch[j].0).abs() <= WINDOW_S))
            .collect();
        if add.is_empty() {
            break;
        }
        add.into_iter().for_each(|i| sky[i] = true);
    }
    let sky_t: Vec<(f64, String)> = per_epoch.into_iter().zip(sky).filter(|(_, s)| *s).map(|(e, _)| (e.0, e.1)).collect();
    let mut prev = f64::MIN;
    for (t, iso) in &sky_t {
        match out.fault_windows.last_mut() {
            Some(w) if t - prev <= WINDOW_S => w[1] = iso.clone(),
            _ => out.fault_windows.push([iso.clone(), iso.clone()]),
        }
        prev = *t;
    }
    let (fault, kept): (Vec<Flag>, Vec<Flag>) = flags.into_iter()
        .partition(|f| sky_t.iter().any(|s| (f.t - s.0).abs() <= WINDOW_S));
    out.in_fault_windows = fault.len();
    out.flagged = kept.len();

    // spells: runs of one satellite; unhealthy records only next to the healthy spells
    let healthy = runs(&kept);
    let attack: Vec<f64> = healthy.iter().flatten().map(|f| f.t).collect();
    let near = |t: f64| attack.iter().any(|a| (t - a).abs() <= WINDOW_S);
    let sick: Vec<Flag> = sick_flags.into_iter().filter(|f| !sky_t.iter().any(|s| (f.t - s.0).abs() <= WINDOW_S)).collect();
    let wrong_orbit: Vec<String> = sick.iter().filter(|f| !near(f.t)).map(|f| f.sat.clone()).collect();
    let sick: Vec<Flag> = sick.into_iter().filter(|f| !wrong_orbit.contains(&f.sat)).collect();
    out.flagged += sick.len();
    let unhealthy = runs(&sick);
    out.spells = healthy.iter().map(|r| spell(r, false)).chain(unhealthy.iter().map(|r| spell(r, true))).collect();
    out.spells.sort_by(|a, b| a.start.cmp(&b.start).then(a.satellite.cmp(&b.satellite)));

    let in_spells: usize = out.spells.iter().map(|s| s.epochs).sum();
    let n = |k: usize, word: &str| format!("{k} {word}{}", if k == 1 { "" } else { "s" });
    out.verdict = if !out.spells.is_empty() {
        let mut sats: Vec<&str> = out.spells.iter().map(|s| s.satellite.as_str()).collect();
        sats.sort_unstable();
        sats.dedup();
        let mut sick: Vec<&str> = out.spells.iter().filter(|s| s.unhealthy_record).map(|s| s.satellite.as_str()).collect();
        sick.sort_unstable();
        sick.dedup();
        format!("Non-authentic signals: {} in {} ({}) do not fit the real satellite{}",
                n(in_spells, "observation"), n(out.spells.len(), "spell"), sats.join(", "),
                if sick.is_empty() { String::new() } else {
                    format!(" ({} marked unhealthy, judged next to the others)", sick.join(", "))
                })
    } else if out.flagged > 0 {
        format!("No sustained non-authentic signal: {} off in {tested} tested", n(out.flagged, "isolated observation"))
    } else {
        format!("No signal off the real satellite in {tested} tested observations")
    };
    if !out.fault_windows.is_empty() {
        out.verdict += &format!("; {} set aside ({}, 20 or more satellites off at once)",
                                n(out.fault_windows.len(), "fault window"), n(out.in_fault_windows, "flag"));
    }
    out
}

/// Runs of one satellite's flags, two or more epochs, gaps up to `SPELL_GAP_S`. Flags are in time order.
fn runs(flags: &[Flag]) -> Vec<Vec<&Flag>> {
    let mut by_sat: HashMap<&str, Vec<&Flag>> = HashMap::new();
    for f in flags {
        by_sat.entry(&f.sat).or_default().push(f);
    }
    let mut out = Vec::new();
    for fs in by_sat.into_values() {
        let mut start = 0;
        for i in 1..=fs.len() {
            if i < fs.len() && fs[i].t - fs[i - 1].t <= SPELL_GAP_S {
                continue;
            }
            if i - start >= 2 {
                out.push(fs[start..i].to_vec());
            }
            start = i;
        }
    }
    out
}

fn spell(run: &[&Flag], unhealthy_record: bool) -> DopplerSpell {
    let cn0: Vec<f64> = run.iter().filter_map(|f| f.cn0).collect();
    DopplerSpell {
        satellite: run[0].sat.clone(),
        start: run[0].iso.clone(),
        end: run[run.len() - 1].iso.clone(),
        epochs: run.len(),
        max_offset_hz: run.iter().map(|f| f.hz).max_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.0).round(),
        range_offset_km: (median(run.iter().map(|f| f.pr_km).collect()) * 10.0).round() / 10.0,
        cn0: if cn0.is_empty() { 0.0 } else { median(cn0) },
        real_elevation_deg: (median(run.iter().map(|f| f.el).collect()) * 10.0).round() / 10.0,
        // the middle epoch's, not a median: a median of azimuths breaks where they wrap past north
        real_azimuth_deg: (run[run.len() / 2].az * 10.0).round() / 10.0,
        unhealthy_record,
        points: run.iter().map(|f| DopplerPoint {
            time: f.iso.clone(),
            cn0: f.cn0.unwrap_or(0.0),
            offset_hz: f.hz.round(),
            range_offset_km: (f.pr_km * 10.0).round() / 10.0,
        }).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::navigation::KeplerianEphemeris;

    /// The genuine G01 record of BKG's BRDC00WRD file of 2026-01-01 (toc 2025-12-31 12:00),
    /// copied `n` times along its orbit (m0 steps of `step` rad) to make a sky near the zenith
    fn sky(n: usize, step: f64) -> (NavigationData, Ecef) {
        let base = KeplerianEphemeris {
            prn: 1, system: 'G', toc: Epoch::new(2025, 12, 31, 12, 0, 0.0), week: 2399,
            crs: -22.53125, delta_n: 4.722339408403e-09, m0: 2.266294963116, cuc: -1.205131411552e-06,
            e: 1.284279860556e-03, cus: -4.991888999939e-07, sqrt_a: 5153.638978958, toe: 302400.0,
            cic: -4.284083843231e-08, omega0: -2.018929207362, cis: 5.774199962616e-08, i0: 0.9582966768574,
            crc: 385.125, omega: -5.651360064688e-02, omega_dot: -8.607858426046e-09, idot: 8.214627762737e-12,
            ..Default::default()
        };
        let mut nav = NavigationData::default();
        for k in 0..n {
            let rec = KeplerianEphemeris { prn: k as u32 + 1, m0: base.m0 + step * (k as f64 - n as f64 / 2.0), ..base.clone() };
            nav.gps_ephemeris.insert(format!("G{:02}", k + 1), vec![rec]);
        }
        let s = compute_satellite_position(&nav, &format!("G{:02}", n / 2 + 1), &Epoch::new(2025, 12, 31, 12, 0, 0.0)).unwrap();
        let r = (s.x * s.x + s.y * s.y + s.z * s.z).sqrt() / 6_378_137.0;
        (nav, Ecef::new(s.x / r, s.y / r, s.z / r))
    }

    /// Epochs every 30 s from 12:00; `fake(k)` gives satellite k's extra (Hz, m), None to omit it
    fn observe(nav: &NavigationData, rx: Ecef, n: usize, epochs: usize, fake: impl Fn(usize) -> Option<(f64, f64)>) -> RinexObsData {
        let mut obs = RinexObsData { version: 3.04, approx_position: Some(rx), interval: 30.0, ..Default::default() };
        obs.obs_types.insert("G".into(), vec!["C1C".into(), "D1C".into(), "S1C".into()]);
        for e in 0..epochs {
            let t = Epoch::new(2025, 12, 31, 12, 0, 30.0 * e as f64);
            let mut observations = HashMap::new();
            for k in 0..n {
                let Some((dhz, dm)) = fake(k) else { continue };
                let sat = format!("G{:02}", k + 1);
                let s0 = compute_satellite_position(nav, &sat, &t).unwrap();
                let s1 = compute_satellite_position(nav, &sat, &shift(&t, 1.0)).unwrap();
                let doppler = -(dist(&s1, &rx) - dist(&s0, &rx)) * 1575.42e6 / C + 250.0 + dhz; // +250 Hz receiver drift
                let range = dist(&s0, &rx) + 29_979.0 + dm;                                    // +0.1 ms receiver clock
                let mut so = SatelliteObs::default();
                for (c, v) in [("C1C", range), ("D1C", doppler), ("S1C", 45.0)] {
                    so.values.insert(c.into(), ObsValue { value: v, lli: None, ssi: None });
                }
                observations.insert(sat, so);
            }
            obs.epochs.push(EpochData { epoch: t, flag: 0, observations });
        }
        obs
    }

    #[test]
    fn a_counterfeit_signal_is_flagged_and_genuine_ones_fit() {
        let (mut nav, rx) = sky(8, 0.03);
        nav.gps_ephemeris.get_mut("G08").unwrap()[0].health = 63.0; // unhealthy and genuine: not tested, not flagged
        // G07 counterfeit: 300 Hz and 200 km off the real satellite
        let obs = observe(&nav, rx, 8, 4, |k| Some(if k == 6 { (300.0, 200_000.0) } else { (0.0, 0.0) }));
        let d = assess(&obs, &nav, &TimeIntegrity::default());
        assert!(d.applicable, "{}", d.verdict);
        assert_eq!(d.tested, 28, "7 satellites x 4 epochs, G08 skipped");
        assert_eq!((d.flagged, d.in_fault_windows), (4, 0));
        assert_eq!(d.spells.len(), 1);
        let s = &d.spells[0];
        assert_eq!((s.satellite.as_str(), s.epochs, s.max_offset_hz), ("G07", 4, 300.0));
        assert!((s.range_offset_km - 200.0).abs() < 1.0, "{}", s.range_offset_km);
        assert!(s.real_elevation_deg > 60.0 && s.cn0 == 45.0);
        assert!((0.0..360.0).contains(&s.real_azimuth_deg), "{}", s.real_azimuth_deg);
        assert_eq!(s.points.len(), 4);
        assert!(s.points.iter().all(|p| p.cn0 == 45.0 && p.offset_hz == 300.0 && (p.range_offset_km - 200.0).abs() < 1.0));
        assert!(s.points.windows(2).all(|w| w[0].time < w[1].time) && s.points[0].time == s.start);
        assert!(d.spread_p95_hz < 0.01, "genuine spread {}", d.spread_p95_hz);
        assert!(d.verdict.starts_with("Non-authentic signals: 4 observations in 1 spell (G07)"), "{}", d.verdict);
    }

    #[test]
    fn an_unhealthy_satellite_is_judged_next_to_the_other_spells() {
        let (mut nav, rx) = sky(8, 0.03);
        nav.gps_ephemeris.get_mut("G08").unwrap()[0].health = 63.0;
        // G07 (healthy) and G08 (unhealthy) both counterfeit, as when a spoofer fakes the whole almanac
        let obs = observe(&nav, rx, 8, 4, |k| Some(match k { 6 => (300.0, 200_000.0), 7 => (-500.0, 300_000.0), _ => (0.0, 0.0) }));
        let d = assess(&obs, &nav, &TimeIntegrity::default());
        assert_eq!((d.tested, d.flagged, d.spells.len()), (28, 8, 2), "{}", d.verdict);
        let s = d.spells.iter().find(|s| s.satellite == "G08").unwrap();
        assert!(s.unhealthy_record && s.epochs == 4 && s.max_offset_hz == -500.0, "{s:?}");
        assert!(!d.spells.iter().find(|s| s.satellite == "G07").unwrap().unhealthy_record);
        assert!(d.verdict.ends_with("(G08 marked unhealthy, judged next to the others)"), "{}", d.verdict);
    }

    #[test]
    fn an_unhealthy_satellite_off_on_its_own_has_a_wrong_orbit() {
        let (mut nav, rx) = sky(8, 0.03);
        nav.gps_ephemeris.get_mut("G08").unwrap()[0].health = 63.0;
        // only G08 is off: its record is wrong, nothing is counterfeit
        let obs = observe(&nav, rx, 8, 4, |k| Some(if k == 7 { (-500.0, 300_000.0) } else { (0.0, 0.0) }));
        let d = assess(&obs, &nav, &TimeIntegrity::default());
        assert_eq!((d.flagged, d.spells.len()), (0, 0), "{}", d.verdict);
        // off all along, it stays out even while G07 is counterfeit (12:04 to 12:05:30)
        let mut obs = observe(&nav, rx, 8, 12, |k| Some(if k == 7 { (-500.0, 300_000.0) } else { (0.0, 0.0) }));
        for ep in obs.epochs.iter_mut().skip(8) {
            let g07 = ep.observations.get_mut("G07").unwrap();
            g07.values.get_mut("D1C").unwrap().value += 300.0;
            g07.values.get_mut("C1C").unwrap().value += 200_000.0;
        }
        let d = assess(&obs, &nav, &TimeIntegrity::default());
        assert_eq!(d.spells.iter().map(|s| s.satellite.as_str()).collect::<Vec<_>>(), ["G07"], "{}", d.verdict);
    }

    #[test]
    fn the_whole_sky_off_at_once_is_a_fault_not_a_signal() {
        let (nav, rx) = sky(22, 0.01);
        // every satellite but the median one (G12) 400 Hz x k and 200 km x k off, as in a station or data fault
        let obs = observe(&nav, rx, 22, 3, |k| Some((400.0 * (k as f64 - 10.5), 200_000.0 * (k as f64 - 10.5))));
        let d = assess(&obs, &nav, &TimeIntegrity::default());
        assert_eq!((d.flagged, d.in_fault_windows, d.spells.len()), (0, 63, 0), "{}", d.verdict);
        assert_eq!(d.fault_windows.len(), 1);
        assert!(d.verdict.contains("1 fault window set aside (63 flags"), "{}", d.verdict);
    }

    #[test]
    fn untrusted_dates_and_missing_doppler_are_not_tested() {
        let (nav, rx) = sky(6, 0.03);
        let mut obs = observe(&nav, rx, 6, 2, |_| Some((0.0, 0.0)));
        let late = TimeIntegrity { implausible_date: true, ..Default::default() };
        assert!(assess(&obs, &nav, &late).verdict.starts_with("Not tested: the date"));
        obs.obs_types.insert("G".into(), vec!["C1C".into(), "S1C".into()]);
        let d = assess(&obs, &nav, &TimeIntegrity::default());
        assert!(!d.applicable && d.verdict == "Not tested: no Doppler observations", "{}", d.verdict);
    }
}
