//! Navigation file parser and satellite position computation
//!
//! Supports BRDC navigation files for GPS, GLONASS, Galileo, BeiDou

use crate::types::*;
use crate::{GM_WGS84, OMEGA_EARTH, GM_GLO, RE_GLO, J2_GLO, OMEGA_GLO};
use std::collections::HashMap;

/// GPS/Galileo/BeiDou Keplerian ephemeris
#[derive(Debug, Clone, Default)]
pub struct KeplerianEphemeris {
    pub prn: u32,
    pub system: char,
    pub toc: Epoch,
    pub af0: f64,
    pub af1: f64,
    pub af2: f64,
    pub iode: f64,
    pub crs: f64,
    pub delta_n: f64,
    pub m0: f64,
    pub cuc: f64,
    pub e: f64,
    pub cus: f64,
    pub sqrt_a: f64,
    pub toe: f64,
    pub cic: f64,
    pub omega0: f64,
    pub cis: f64,
    pub i0: f64,
    pub crc: f64,
    pub omega: f64,
    pub omega_dot: f64,
    pub idot: f64,
    pub week: i32,
    /// SV health (GPS, QZSS), SV health bits (Galileo) or SatH1 (BeiDou); 0 = healthy
    pub health: f64,
}

/// GLONASS state vector ephemeris
#[derive(Debug, Clone, Default)]
pub struct GlonassEphemeris {
    pub prn: u32,
    pub toc: Epoch,
    pub tau_n: f64,
    pub gamma_n: f64,
    pub tk: f64,
    pub x: f64,
    pub vx: f64,
    pub ax: f64,
    pub y: f64,
    pub vy: f64,
    pub ay: f64,
    pub z: f64,
    pub vz: f64,
    pub az: f64,
    pub fcn: i32,
}

/// Navigation data container
#[derive(Debug, Clone, Default)]
pub struct NavigationData {
    /// KEY IS STRING (satellite ID like "G01")
    pub gps_ephemeris: HashMap<String, Vec<KeplerianEphemeris>>,
    pub galileo_ephemeris: HashMap<String, Vec<KeplerianEphemeris>>,
    pub beidou_ephemeris: HashMap<String, Vec<KeplerianEphemeris>>,
    pub glonass_ephemeris: HashMap<String, Vec<GlonassEphemeris>>,
    /// KEY IS STRING (PRN as string)
    pub glonass_fcn: HashMap<String, i32>,
    /// GPS records dropped as counterfeit, see `counterfeit_gps_record`
    pub dropped_gps_records: usize,
}

impl NavigationData {
    pub fn has_data(&self) -> bool {
        !self.gps_ephemeris.is_empty() ||
        !self.galileo_ephemeris.is_empty() ||
        !self.beidou_ephemeris.is_empty() ||
        !self.glonass_ephemeris.is_empty()
    }
    
    pub fn satellite_count(&self) -> usize {
        self.gps_ephemeris.len() +
        self.galileo_ephemeris.len() +
        self.beidou_ephemeris.len() +
        self.glonass_ephemeris.len()
    }
}

/// Parse navigation file
pub fn parse_navigation(content: &[u8]) -> Result<NavigationData, String> {
    let text = crate::rinex::ascii_text(content);
    let lines: Vec<&str> = text.lines().collect();
    
    let mut nav_data = NavigationData::default();
    let mut header_end = 0;
    let mut nav_version = 3.0f64;
    
    // Parse header
    for (i, line) in lines.iter().enumerate() {
        if line.len() < 60 {
            continue;
        }
        
        let label = &line[60.min(line.len())..].trim();
        
        if label.contains("RINEX VERSION") {
            if let Ok(ver) = line[0..9].trim().parse::<f64>() {
                nav_version = ver;
            }
        } else if label.contains("END OF HEADER") {
            header_end = i + 1;
            break;
        }
    }
    
    if header_end == 0 {
        return Err("No END OF HEADER found".to_string());
    }
    
    // Parse ephemeris records
    let eph_lines = &lines[header_end..];
    let mut i = 0;
    
    while i < eph_lines.len() {
        let line = eph_lines[i];
        
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        
        // Determine system from first character (RINEX 3.x) or from file type
        let sys_char = if nav_version >= 3.0 {
            line.chars().next().unwrap_or('G')
        } else {
            'G' // RINEX 2.x GPS nav
        };
        
        match sys_char {
            'G' | 'E' | 'C' | 'J' => {
                // Keplerian ephemeris (GPS, Galileo, BeiDou, QZSS)
                if i + 7 < eph_lines.len() {
                    if let Some(eph) = parse_keplerian_ephemeris(&eph_lines[i..i+8], sys_char, nav_version) {
                        if sys_char == 'G' && counterfeit_gps_record(&eph) {
                            nav_data.dropped_gps_records += 1;
                            i += 8;
                            continue;
                        }
                        let sat_id = format!("{}{:02}", sys_char, eph.prn);
                        let map = match sys_char {
                            'G' | 'J' => &mut nav_data.gps_ephemeris,
                            'E' => &mut nav_data.galileo_ephemeris,
                            'C' => &mut nav_data.beidou_ephemeris,
                            _ => &mut nav_data.gps_ephemeris,
                        };
                        map.entry(sat_id).or_insert_with(Vec::new).push(eph);
                    }
                    i += 8;
                } else {
                    i += 1;
                }
            }
            'R' => {
                // GLONASS state vector ephemeris
                if i + 3 < eph_lines.len() {
                    if let Some(eph) = parse_glonass_ephemeris(&eph_lines[i..i+4]) {
                        let sat_id = format!("R{:02}", eph.prn);
                        if eph.fcn != 0 {
                            nav_data.glonass_fcn.insert(eph.prn.to_string(), eph.fcn);
                        }
                        nav_data.glonass_ephemeris.entry(sat_id).or_insert_with(Vec::new).push(eph);
                    }
                    i += 4;
                } else {
                    i += 1;
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    
    Ok(nav_data)
}

/// A GPS record with an orbit whose nine perturbation terms are all exactly zero. No control
/// segment broadcasts one, but merged BRDC files carried them in 2025-2026 (35 % of the GPS
/// records of BKG's merged file on 1 January 2026): relabelled orbits 13,000-53,000 km off, or
/// the right orbit with a zeroed clock (up to ~200 km of range). Picked by toc, they corrupt
/// skyplots, visibility and the spoofing check. Dropping them removed none of 457,593 genuine
/// records from clean stations (EuroVeil time-purity study, 2026).
fn counterfeit_gps_record(e: &KeplerianEphemeris) -> bool {
    e.sqrt_a > 1000.0
        && [e.crs, e.crc, e.cus, e.cuc, e.cis, e.cic, e.delta_n, e.idot, e.omega_dot].iter().all(|v| *v == 0.0)
}

fn parse_keplerian_ephemeris(lines: &[&str], sys: char, version: f64) -> Option<KeplerianEphemeris> {
    if lines.len() < 8 {
        return None;
    }
    
    let line0 = lines[0];
    
    // Parse PRN and time of clock
    let (prn, toc) = if version >= 3.0 {
        // RINEX 3.x: "G01 2024 06 15 12 00 00..."
        let prn: u32 = line0[1..3].trim().parse().ok()?;
        let toc = Epoch {
            year: line0[4..8].trim().parse().ok()?,
            month: line0[9..11].trim().parse().ok()?,
            day: line0[12..14].trim().parse().ok()?,
            hour: line0[15..17].trim().parse().ok()?,
            minute: line0[18..20].trim().parse().ok()?,
            second: line0[21..23].trim().parse().ok()?,
        };
        (prn, toc)
    } else {
        // RINEX 2.x: " 1 24  6 15 12  0  0.0..."
        let prn: u32 = line0[0..2].trim().parse().ok()?;
        let year_2d: i32 = line0[3..5].trim().parse().ok()?;
        let year = if year_2d >= 80 { 1900 + year_2d } else { 2000 + year_2d };
        let toc = Epoch {
            year,
            month: line0[6..8].trim().parse().ok()?,
            day: line0[9..11].trim().parse().ok()?,
            hour: line0[12..14].trim().parse().ok()?,
            minute: line0[15..17].trim().parse().ok()?,
            second: line0[17..22].trim().parse().ok()?,
        };
        (prn, toc)
    };
    
    // Helper to parse D-format scientific notation
    let parse_d = |s: &str| -> f64 {
        s.trim().replace('D', "E").replace('d', "e").parse().unwrap_or(0.0)
    };
    
    // Parse clock parameters from line 0
    let af0 = parse_d(&line0[23.min(line0.len())..42.min(line0.len())]);
    let af1 = parse_d(&line0[42.min(line0.len())..61.min(line0.len())]);
    let af2 = parse_d(&line0[61.min(line0.len())..80.min(line0.len())]);
    
    // Parse broadcast orbit parameters
    let get_field = |line: &str, start: usize| -> f64 {
        if line.len() > start {
            parse_d(&line[start.min(line.len())..(start + 19).min(line.len())])
        } else {
            0.0
        }
    };
    
    let l1 = lines[1];
    let l2 = lines[2];
    let l3 = lines[3];
    let l4 = lines[4];
    let l5 = lines[5];
    let l6 = lines[6];

    let offset = if version >= 3.0 { 4 } else { 3 };
    
    Some(KeplerianEphemeris {
        prn,
        system: sys,
        toc,
        af0,
        af1,
        af2,
        iode: get_field(l1, offset),
        crs: get_field(l1, offset + 19),
        delta_n: get_field(l1, offset + 38),
        m0: get_field(l1, offset + 57),
        cuc: get_field(l2, offset),
        e: get_field(l2, offset + 19),
        cus: get_field(l2, offset + 38),
        sqrt_a: get_field(l2, offset + 57),
        toe: get_field(l3, offset),
        cic: get_field(l3, offset + 19),
        omega0: get_field(l3, offset + 38),
        cis: get_field(l3, offset + 57),
        i0: get_field(l4, offset),
        crc: get_field(l4, offset + 19),
        omega: get_field(l4, offset + 38),
        omega_dot: get_field(l4, offset + 57),
        idot: get_field(l5, offset),
        week: get_field(l5, offset + 38) as i32,
        health: get_field(l6, offset + 19),
    })
}

fn parse_glonass_ephemeris(lines: &[&str]) -> Option<GlonassEphemeris> {
    if lines.len() < 4 {
        return None;
    }
    
    let line0 = lines[0];
    
    // Parse PRN and time
    let prn: u32 = line0[1..3].trim().parse().ok()?;
    let toc = Epoch {
        year: line0[4..8].trim().parse().ok()?,
        month: line0[9..11].trim().parse().ok()?,
        day: line0[12..14].trim().parse().ok()?,
        hour: line0[15..17].trim().parse().ok()?,
        minute: line0[18..20].trim().parse().ok()?,
        second: line0[21..23].trim().parse().ok()?,
    };
    
    let parse_d = |s: &str| -> f64 {
        s.trim().replace('D', "E").replace('d', "e").parse().unwrap_or(0.0)
    };
    
    let get_field = |line: &str, start: usize| -> f64 {
        if line.len() > start {
            parse_d(&line[start.min(line.len())..(start + 19).min(line.len())])
        } else {
            0.0
        }
    };
    
    let l1 = lines[1];
    let l2 = lines[2];
    let l3 = lines[3];
    
    Some(GlonassEphemeris {
        prn,
        toc,
        tau_n: parse_d(&line0[23.min(line0.len())..42.min(line0.len())]),
        gamma_n: parse_d(&line0[42.min(line0.len())..61.min(line0.len())]),
        tk: parse_d(&line0[61.min(line0.len())..80.min(line0.len())]),
        x: get_field(l1, 4) * 1000.0,  // km to m
        vx: get_field(l1, 23) * 1000.0,
        ax: get_field(l1, 42) * 1000.0,
        y: get_field(l2, 4) * 1000.0,
        vy: get_field(l2, 23) * 1000.0,
        ay: get_field(l2, 42) * 1000.0,
        z: get_field(l3, 4) * 1000.0,
        vz: get_field(l3, 23) * 1000.0,
        az: get_field(l3, 42) * 1000.0,
        fcn: get_field(l2, 61) as i32,
    })
}

/// Compute satellite position at given epoch
pub fn compute_satellite_position(
    nav_data: &NavigationData,
    sat_id: &str,
    epoch: &Epoch,
) -> Option<Ecef> {
    let sys = sat_id.chars().next()?;
    
    match sys {
        'G' | 'J' => {
            let ephs = nav_data.gps_ephemeris.get(sat_id)?;
            let eph = find_closest_ephemeris(ephs, epoch)?;
            compute_keplerian_position(eph, epoch, GM_WGS84, OMEGA_EARTH, 0.0, false)
        }
        'E' => {
            let ephs = nav_data.galileo_ephemeris.get(sat_id)?;
            let eph = find_closest_ephemeris(ephs, epoch)?;
            compute_keplerian_position(eph, epoch, GM_WGS84, OMEGA_EARTH, 0.0, false)
        }
        'C' => {
            let ephs = nav_data.beidou_ephemeris.get(sat_id)?;
            let eph = find_closest_ephemeris(ephs, epoch)?;
            // BeiDou uses CGCS2000 which is very close to WGS84. toe is in BeiDou time, and the
            // GEO satellites need the BDS ICD transformation (without it they are ~3,700 km off)
            compute_keplerian_position(eph, epoch, GM_WGS84, OMEGA_EARTH, BDT_MINUS_GPST_S, bds_geo(sat_id))
        }
        'R' => {
            let ephs = nav_data.glonass_ephemeris.get(sat_id)?;
            let eph = find_closest_glonass_ephemeris(ephs, epoch)?;
            compute_glonass_position(eph, epoch)
        }
        _ => None,
    }
}

/// The GPS, QZSS, Galileo or BeiDou record `compute_satellite_position` uses for `sat_id` at `epoch`
pub fn keplerian_record<'a>(nav_data: &'a NavigationData, sat_id: &str, epoch: &Epoch) -> Option<&'a KeplerianEphemeris> {
    let map = match sat_id.chars().next()? {
        'G' | 'J' => &nav_data.gps_ephemeris,
        'E' => &nav_data.galileo_ephemeris,
        'C' => &nav_data.beidou_ephemeris,
        _ => return None,
    };
    find_closest_ephemeris(map.get(sat_id)?, epoch)
}

fn find_closest_ephemeris<'a>(ephs: &'a [KeplerianEphemeris], epoch: &Epoch) -> Option<&'a KeplerianEphemeris> {
    if ephs.is_empty() {
        return None;
    }
    
    let target_jd = epoch.julian_date();
    
    // Find closest ephemeris within validity window (±4 hours for GPS/Galileo/BeiDou)
    let max_age_days = 4.0 / 24.0;  // 4 hours in days
    
    ephs.iter()
        .filter(|e| (e.toc.julian_date() - target_jd).abs() < max_age_days)
        .min_by(|a, b| {
            let diff_a = (a.toc.julian_date() - target_jd).abs();
            let diff_b = (b.toc.julian_date() - target_jd).abs();
            diff_a.partial_cmp(&diff_b).unwrap_or(std::cmp::Ordering::Equal)
        })
}

fn find_closest_glonass_ephemeris<'a>(ephs: &'a [GlonassEphemeris], epoch: &Epoch) -> Option<&'a GlonassEphemeris> {
    if ephs.is_empty() {
        return None;
    }
    
    let target_jd = epoch.julian_date();
    
    let max_age_days = GLONASS_SPAN_S / 86400.0;

    ephs.iter()
        .filter(|e| (e.toc.julian_date() - target_jd).abs() < max_age_days)
        .min_by(|a, b| {
            let diff_a = (a.toc.julian_date() - target_jd).abs();
            let diff_b = (b.toc.julian_date() - target_jd).abs();
            diff_a.partial_cmp(&diff_b).unwrap_or(std::cmp::Ordering::Equal)
        })
}

/// BeiDou time (BDT) minus GPS time, in seconds
const BDT_MINUS_GPST_S: f64 = -14.0;

/// How far from a GLONASS record (toc) it is picked and propagated. A record is broadcast
/// every 30 min, but the RK4 propagation holds ~0.4 km at 4 h (p99 0.7 km), ~0.001 deg of
/// elevation. A merged daily BRDC file runs about an hour behind; with 1 h, satellites
/// dropped out between reloads and an elevation mask flickered every 30 min.
const GLONASS_SPAN_S: f64 = 4.0 * 3600.0;

/// BeiDou GEO satellites: C01-C05 (BDS-2) and C59 onwards (BDS-3), as in RTKLIB
pub fn bds_geo(sat_id: &str) -> bool {
    sat_id.get(1..).and_then(|p| p.parse::<u32>().ok()).is_some_and(|p| p <= 5 || p >= 59)
}

/// `time_shift_s`: the system's time minus GPS time (toe is in the system's time);
/// `geo`: a BeiDou GEO satellite, which uses the BDS ICD transformation
fn compute_keplerian_position(eph: &KeplerianEphemeris, epoch: &Epoch, gm: f64, omega_e: f64,
                              time_shift_s: f64, geo: bool) -> Option<Ecef> {
    let a = eph.sqrt_a * eph.sqrt_a;
    let n0 = (gm / (a * a * a)).sqrt();
    let n = n0 + eph.delta_n;

    // Time from ephemeris reference epoch
    let (_, t_tow) = epoch.to_gps_time();
    let mut dt = t_tow + time_shift_s - eph.toe;
    
    // Week rollover
    if dt > 302400.0 {
        dt -= 604800.0;
    } else if dt < -302400.0 {
        dt += 604800.0;
    }
    
    // Mean anomaly
    let m = eph.m0 + n * dt;
    
    // Eccentric anomaly (Newton-Raphson)
    let mut e_anom = m;
    for _ in 0..10 {
        let f = e_anom - eph.e * e_anom.sin() - m;
        let fp = 1.0 - eph.e * e_anom.cos();
        e_anom -= f / fp;
    }
    
    // True anomaly
    let sin_e = e_anom.sin();
    let cos_e = e_anom.cos();
    let v = ((1.0 - eph.e * eph.e).sqrt() * sin_e).atan2(cos_e - eph.e);
    
    // Argument of latitude
    let phi = v + eph.omega;
    let sin_2phi = (2.0 * phi).sin();
    let cos_2phi = (2.0 * phi).cos();
    
    // Corrections
    let du = eph.cus * sin_2phi + eph.cuc * cos_2phi;
    let dr = eph.crs * sin_2phi + eph.crc * cos_2phi;
    let di = eph.cis * sin_2phi + eph.cic * cos_2phi;
    
    let u = phi + du;
    let r = a * (1.0 - eph.e * cos_e) + dr;
    let i = eph.i0 + eph.idot * dt + di;
    
    // Positions in orbital plane
    let x_op = r * u.cos();
    let y_op = r * u.sin();
    
    // Corrected longitude of ascending node (a BeiDou GEO leaves out the Earth's rotation
    // since toe here and applies it in the rotation below)
    let omega = if geo {
        eph.omega0 + eph.omega_dot * dt - omega_e * eph.toe
    } else {
        eph.omega0 + (eph.omega_dot - omega_e) * dt - omega_e * eph.toe
    };

    // ECEF coordinates
    let cos_omega = omega.cos();
    let sin_omega = omega.sin();
    let cos_i = i.cos();
    let sin_i = i.sin();
    
    let x = x_op * cos_omega - y_op * cos_i * sin_omega;
    let y = x_op * sin_omega + y_op * cos_i * cos_omega;
    let z = y_op * sin_i;

    if !geo {
        return Some(Ecef::new(x, y, z));
    }
    // BeiDou GEO (BDS ICD): ECEF = Rz(omega_e * dt) . Rx(-5 deg) . (x, y, z)
    let (s5, c5) = (-5.0f64).to_radians().sin_cos();
    let (so, co) = (omega_e * dt).sin_cos();
    Some(Ecef::new(
        x * co + y * so * c5 + z * so * s5,
        -x * so + y * co * c5 + z * co * s5,
        -y * s5 + z * c5,
    ))
}

fn compute_glonass_position(eph: &GlonassEphemeris, epoch: &Epoch) -> Option<Ecef> {
    // Time difference from ephemeris epoch
    let dt = epoch.diff_seconds(&eph.toc);
    
    if dt.abs() > GLONASS_SPAN_S {
        return None; // Ephemeris too old
    }
    
    // Initial state vector
    let mut state = [
        eph.x, eph.y, eph.z,
        eph.vx, eph.vy, eph.vz,
    ];
    let accel = [eph.ax, eph.ay, eph.az];
    
    // RK4 integration
    let step: f64 = if dt > 0.0 { 60.0 } else { -60.0 };
    let mut t: f64 = 0.0;
    
    while t.abs() < dt.abs() {
        let h = if (dt - t).abs() < step.abs() {
            dt - t
        } else {
            step
        };
        
        rk4_step(&mut state, &accel, h);
        t += h;
    }
    
    Some(Ecef::new(state[0], state[1], state[2]))
}

fn rk4_step(state: &mut [f64; 6], accel: &[f64; 3], h: f64) {
    let k1 = glonass_derivatives(state, accel);
    
    let mut s2 = *state;
    for i in 0..6 {
        s2[i] += h * 0.5 * k1[i];
    }
    let k2 = glonass_derivatives(&s2, accel);
    
    let mut s3 = *state;
    for i in 0..6 {
        s3[i] += h * 0.5 * k2[i];
    }
    let k3 = glonass_derivatives(&s3, accel);
    
    let mut s4 = *state;
    for i in 0..6 {
        s4[i] += h * k3[i];
    }
    let k4 = glonass_derivatives(&s4, accel);
    
    for i in 0..6 {
        state[i] += h * (k1[i] + 2.0 * k2[i] + 2.0 * k3[i] + k4[i]) / 6.0;
    }
}

fn glonass_derivatives(state: &[f64; 6], accel: &[f64; 3]) -> [f64; 6] {
    let x = state[0];
    let y = state[1];
    let z = state[2];
    let vx = state[3];
    let vy = state[4];
    let vz = state[5];
    
    let r = (x * x + y * y + z * z).sqrt();
    let r2 = r * r;
    let r3 = r2 * r;
    // r5 and rho reserved for higher-order perturbations
    let _r5 = r3 * r2;
    
    let rho2 = x * x + y * y;
    let _rho = rho2.sqrt();
    
    // J2 perturbation
    let c = -GM_GLO / r3;
    let j2_factor = 1.5 * J2_GLO * RE_GLO * RE_GLO / r2;
    let z2_r2 = z * z / r2;
    
    let ax = c * x * (1.0 + j2_factor * (1.0 - 5.0 * z2_r2))
           + OMEGA_GLO * OMEGA_GLO * x
           + 2.0 * OMEGA_GLO * vy
           + accel[0];
           
    let ay = c * y * (1.0 + j2_factor * (1.0 - 5.0 * z2_r2))
           + OMEGA_GLO * OMEGA_GLO * y
           - 2.0 * OMEGA_GLO * vx
           + accel[1];
           
    let az = c * z * (1.0 + j2_factor * (3.0 - 5.0 * z2_r2))
           + accel[2];
    
    [vx, vy, vz, ax, ay, az]
}

/// Calculate azimuth and elevation from receiver to satellite
pub fn calculate_azel(receiver: &Ecef, satellite: &Ecef) -> (f64, f64) {
    // Get receiver geodetic position
    let (lat, lon, _) = receiver.to_geodetic();
    let lat_rad = lat.to_radians();
    let lon_rad = lon.to_radians();
    
    // Line-of-sight vector in ECEF
    let dx = satellite.x - receiver.x;
    let dy = satellite.y - receiver.y;
    let dz = satellite.z - receiver.z;
    
    // Rotation matrix to ENU
    let sin_lat = lat_rad.sin();
    let cos_lat = lat_rad.cos();
    let sin_lon = lon_rad.sin();
    let cos_lon = lon_rad.cos();
    
    // ENU coordinates
    let e = -sin_lon * dx + cos_lon * dy;
    let n = -sin_lat * cos_lon * dx - sin_lat * sin_lon * dy + cos_lat * dz;
    let u = cos_lat * cos_lon * dx + cos_lat * sin_lon * dy + sin_lat * dz;
    
    // Azimuth (from North, clockwise)
    let az = e.atan2(n).to_degrees();
    let az = if az < 0.0 { az + 360.0 } else { az };
    
    // Elevation
    let horiz = (e * e + n * n).sqrt();
    let el = u.atan2(horiz).to_degrees();
    
    (az, el)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A BeiDou record of the 2026-11-27 BRDC file (toc 00:00:00 BDT, week 1090), fields in RINEX order:
    /// crs, delta_n, m0, cuc, e, cus, sqrt_a, toe, cic, omega0, cis, i0, crc, omega, omega_dot, idot
    fn bds(prn: u32, f: [f64; 16]) -> KeplerianEphemeris {
        let [crs, delta_n, m0, cuc, e, cus, sqrt_a, toe, cic, omega0, cis, i0, crc, omega, omega_dot, idot] = f;
        KeplerianEphemeris {
            prn, system: 'C', toc: Epoch::new(2026, 11, 27, 0, 0, 0.0), week: 1090,
            crs, delta_n, m0, cuc, e, cus, sqrt_a, toe, cic, omega0, cis, i0, crc, omega, omega_dot, idot,
            ..Default::default()
        }
    }

    #[test]
    fn beidou_geo_and_meo_positions_follow_the_bds_icd() {
        let mut nav = NavigationData::default();
        nav.beidou_ephemeris.insert("C02".into(), vec![bds(2, [
            -1.073906250000e+02, 3.331567344581e-09, -1.836056344351, -3.743916749954e-06, 2.838956424966e-04,
            2.957833930850e-05, 6.493419260025e+03, 432000.0, 3.394670784473e-07, -2.733535228840, -2.025626599789e-07,
            4.365504080768e-02, -9.095000000000e+02, -2.298340167550e-01, -2.357241045694e-09, -1.107546133742e-09])]);
        nav.beidou_ephemeris.insert("C20".into(), vec![bds(20, [
            -1.744687500000e+02, 3.023697377704e-09, 2.723896746262, -8.733943104744e-06, 5.727191455662e-04,
            7.620546966791e-06, 5.282641372681e+03, 432000.0, 6.938353180885e-08, -5.584361342494e-02, -3.911554813385e-08,
            9.923883120423e-01, 2.234218750000e+02, -2.932664474961e-02, -6.437053843416e-09, -2.014369620866e-10])]);
        // 00:30:14 GPS time = 00:30:00 BDT, tk = 1800 s
        let t = Epoch::new(2026, 11, 27, 0, 30, 14.0);
        for (sat, want) in [("C02", (7288670.1, 41485907.5, 1955920.4)),      // GEO
                            ("C20", (-25504551.3, 10341317.9, 4714946.2))] {  // MEO
            let p = compute_satellite_position(&nav, sat, &t).expect("position");
            let d = ((p.x - want.0).powi(2) + (p.y - want.1).powi(2) + (p.z - want.2).powi(2)).sqrt();
            assert!(d < 10.0, "{sat}: ({:.1}, {:.1}, {:.1}) is {d:.1} m from {want:?}", p.x, p.y, p.z);
        }
    }

    #[test]
    fn glonass_record_is_used_for_four_hours() {
        let mut nav = NavigationData::default();
        nav.glonass_ephemeris.insert("R01".into(), vec![GlonassEphemeris {
            prn: 1, toc: Epoch::new(2026, 11, 24, 12, 0, 0.0), x: 25510e3, vy: 3953.0, ..Default::default()
        }]);
        assert!(compute_satellite_position(&nav, "R01", &Epoch::new(2026, 11, 24, 15, 30, 0.0)).is_some(), "toc + 210 min");
        assert!(compute_satellite_position(&nav, "R01", &Epoch::new(2026, 11, 24, 16, 30, 0.0)).is_none(), "toc + 270 min");
    }

    #[test]
    fn counterfeit_gps_records_are_dropped() {
        // Two real G01 records of BKG's merged BRDC00WRD file of 2026-01-01: the first has all
        // nine perturbation terms zero and af0 -2.8e-9 s, the second is the genuine broadcast
        let nav = parse_navigation(concat!(
            "     3.04           N: GNSS NAV DATA    M: MIXED            RINEX VERSION / TYPE\n",
            "                                                            END OF HEADER\n",
            "G01 2026 01 01 02 14 56-2.793967723846e-09 0.000000000000e+00 0.000000000000e+00\n",
            "     4.100000000000e+01 0.000000000000e+00 0.000000000000e+00-1.950639538961e+00\n",
            "     0.000000000000e+00 1.328157610260e-03 0.000000000000e+00 5.153421175003e+03\n",
            "     3.600000000000e+05 0.000000000000e+00-2.019467486607e+00 0.000000000000e+00\n",
            "     9.583453920294e-01 0.000000000000e+00-4.245246362980e-03 0.000000000000e+00\n",
            "     0.000000000000e+00 1.000000000000e+00 2.399000000000e+03 0.000000000000e+00\n",
            "     2.000000000000e+00 0.000000000000e+00 0.000000000000e+00 4.100000000000e+01\n",
            "     3.553500000000e+05 4.000000000000e+00\n",
            "G01 2025 12 31 12 00 00 3.479672595859e-04-2.842170943040e-12 0.000000000000e+00\n",
            "     2.000000000000e+00-2.253125000000e+01 4.722339408403e-09 2.266294963116e+00\n",
            "    -1.205131411552e-06 1.284279860556e-03-4.991888999939e-07 5.153638978958e+03\n",
            "     3.024000000000e+05-4.284083843231e-08-2.018929207362e+00 5.774199962616e-08\n",
            "     9.582966768574e-01 3.851250000000e+02-5.651360064688e-02-8.607858426046e-09\n",
            "     8.214627762737e-12 1.000000000000e+00 2.399000000000e+03 0.000000000000e+00\n",
            "     2.800000000000e+00 0.000000000000e+00-8.847564458847e-09 2.000000000000e+00\n",
            "     2.951400000000e+05 0.000000000000e+00 0.000000000000e+00 0.000000000000e+00\n",
        ).as_bytes()).expect("parses");
        assert_eq!(nav.dropped_gps_records, 1);
        let kept = &nav.gps_ephemeris["G01"];
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].toc.day, kept[0].toc.hour), (31, 12), "the genuine record is kept");
        assert_eq!(kept[0].health, 0.0, "SV health, orbit line 6");
    }
}
