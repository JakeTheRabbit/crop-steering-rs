use chrono::Utc;
use crop_steering_engine::{SteeringMode, SubstrateProfile};
use crop_steering_store::Store;
use crop_steering_store::models::{DayHourlyOverride, HourlySetpoint, RecipeStage, StrainRecipe};

fn calc_vpd(temp_c: f64, rh_pct: f64) -> f64 {
    let svp = 0.6108 * ((17.27 * temp_c) / (temp_c + 237.3)).exp();
    let vpd = svp * (1.0 - (rh_pct.clamp(10.0, 99.0) / 100.0));
    (vpd * 100.0).round() / 100.0
}

fn is_hour_lit(hour: u8, on_h: u8, off_h: u8) -> bool {
    if on_h < off_h {
        hour >= on_h && hour < off_h
    } else if on_h > off_h {
        hour >= on_h || hour < off_h
    } else {
        true
    }
}

/// Generate a complete 24-hour (`0..=23`) setpoint schedule for a stage with smooth
/// sunrise/sunset PPFD ramps, dawn/dusk climate transitions, and exact Athena steering targets.
pub fn build_stage_hourly_profile(stage: &RecipeStage) -> Vec<HourlySetpoint> {
    let on_h = stage.lights_on_hour % 24;
    let off_h = stage.lights_off_hour % 24;
    let sr = stage.sunrise_ramp_h.min(3);
    let ss = stage.sunset_ramp_h.min(3);

    (0u8..24)
        .map(|h| {
            let lit = is_hour_lit(h, on_h, off_h);
            let hrs_since_on = ((h as i32 - on_h as i32).rem_euclid(24)) as u8;
            let hrs_until_off = ((off_h as i32 - h as i32).rem_euclid(24)) as u8;

            let (ppfd, temp_c, rh_pct, co2_ppm) = if !lit {
                // Dark period: gentle cool-down in first hour after lights-off, then steady night target
                let hrs_since_off = ((h as i32 - off_h as i32).rem_euclid(24)) as u8;
                let t = if hrs_since_off == 0 {
                    stage.day_temp_c * 0.35 + stage.night_temp_c * 0.65
                } else {
                    stage.night_temp_c
                };
                (0.0, t, stage.night_rh_pct, stage.night_co2_ppm)
            } else if sr > 0 && hrs_since_on < sr {
                // Sunrise ramp
                let frac = (hrs_since_on as f64 + 0.55) / (sr as f64 + 0.35);
                let t = stage.night_temp_c + (stage.day_temp_c - stage.night_temp_c) * frac;
                let r = stage.night_rh_pct + (stage.day_rh_pct - stage.night_rh_pct) * frac;
                let c = stage.night_co2_ppm + (stage.day_co2_ppm - stage.night_co2_ppm) * frac;
                (stage.target_ppfd * frac, t, r, c)
            } else if ss > 0 && hrs_until_off <= ss {
                // Sunset ramp (dimming lights & beginning evening DIF drop)
                let frac = (hrs_until_off as f64) / (ss as f64 + 0.45);
                let t = stage.night_temp_c
                    + (stage.day_temp_c - stage.night_temp_c) * (0.45 + 0.55 * frac);
                let r = stage.night_rh_pct
                    + (stage.day_rh_pct - stage.night_rh_pct) * (0.45 + 0.55 * frac);
                let c = stage.night_co2_ppm + (stage.day_co2_ppm - stage.night_co2_ppm) * frac;
                (stage.target_ppfd * frac, t, r, c)
            } else {
                // Full daylight plateau
                (
                    stage.target_ppfd,
                    stage.day_temp_c,
                    stage.day_rh_pct,
                    stage.day_co2_ppm,
                )
            };

            let temp_r = (temp_c * 10.0).round() / 10.0;
            let rh_r = (rh_pct * 10.0).round() / 10.0;
            let vpd = calc_vpd(temp_r, rh_r);

            HourlySetpoint {
                hour: h,
                lights_on: lit,
                ppfd: ppfd.round(),
                temp_c: temp_r,
                rh_pct: rh_r,
                vpd_kpa: vpd,
                co2_ppm: co2_ppm.round(),
                feed_ec: stage.feed_ec,
                feed_ph: stage.feed_ph,
                p1_target_vwc: stage.p1_target_vwc,
                p2_threshold_vwc: stage.p2_threshold_vwc,
                dryback_target_pct: stage.dryback_target_pct,
                pore_ec_target: stage.pore_ec_target,
                p2_shot_size_pct: stage.p2_shot_size_pct,
                steering_mode: stage.steering_mode,
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn make_stage(
    id: &str,
    name: &str,
    start_day: u32,
    end_day: u32,
    steering_mode: SteeringMode,
    lights_on_hour: u8,
    lights_off_hour: u8,
    day_temp_c: f64,
    night_temp_c: f64,
    day_rh_pct: f64,
    night_rh_pct: f64,
    day_co2_ppm: f64,
    night_co2_ppm: f64,
    target_ppfd: f64,
    feed_ec: f64,
    feed_ph: f64,
    p1_target_vwc: f64,
    p2_threshold_vwc: f64,
    dryback_target_pct: f64,
    pore_ec_target: f64,
    p2_shot_size_pct: f64,
    athena_formula_note: &str,
) -> RecipeStage {
    let mut s = RecipeStage {
        id: id.into(),
        name: name.into(),
        start_day,
        end_day,
        steering_mode,
        lights_on_hour,
        lights_off_hour,
        sunrise_ramp_h: 1,
        sunset_ramp_h: 1,
        day_temp_c,
        night_temp_c,
        day_rh_pct,
        night_rh_pct,
        day_vpd_kpa: calc_vpd(day_temp_c, day_rh_pct),
        night_vpd_kpa: calc_vpd(night_temp_c, night_rh_pct),
        day_co2_ppm,
        night_co2_ppm,
        target_ppfd,
        feed_ec,
        feed_ph,
        p1_target_vwc,
        p2_threshold_vwc,
        dryback_target_pct,
        pore_ec_target,
        p2_shot_size_pct,
        athena_formula_note: athena_formula_note.into(),
        hourly_profile: Vec::new(),
    };
    s.hourly_profile = build_stage_hourly_profile(&s);
    s
}

/// Five production-ready strain recipes modeled directly after the Athena Crop Steering Handbook
/// (Athena Pro Line & Athena Blended Line across Rockwool and Coco).
pub fn default_athena_recipes() -> Vec<StrainRecipe> {
    let now = Utc::now();

    // 1. Permanent Marker (Rockwool · 63 Days · Athena Pro Line Classic Blueprint)
    let pm_stages = vec![
        make_stage(
            "pm-stretch",
            "W1–W3 · Generative Stretch",
            1,
            21,
            SteeringMode::Generative,
            6,
            18,
            28.0,
            22.8,
            63.0,
            60.0,
            1300.0,
            420.0,
            900.0,
            3.0,
            5.8,
            68.0,
            56.0,
            34.0,
            6.2,
            2.2,
            "Athena Pro Core 11.4g + Pro Bloom 19.0g / gal + Cleanse 2 mL/gal · Target 3.0 EC · 5.8 pH · 0–5% runoff",
        ),
        make_stage(
            "pm-bulk",
            "W4–W6 · Vegetative Bulk",
            22,
            42,
            SteeringMode::Vegetative,
            6,
            18,
            27.2,
            22.0,
            64.0,
            58.0,
            1400.0,
            420.0,
            1050.0,
            3.0,
            5.8,
            70.0,
            64.0,
            18.0,
            5.0,
            3.5,
            "Athena Pro Core 11.4g + Pro Bloom 19.0g / gal · Target 3.0 EC · 5.8 pH · 10–15% runoff to stabilize EC",
        ),
        make_stage(
            "pm-stack",
            "W7–W8 · Generative Stack",
            43,
            56,
            SteeringMode::Generative,
            6,
            18,
            25.4,
            20.4,
            56.0,
            54.0,
            1000.0,
            420.0,
            920.0,
            2.8,
            5.9,
            67.0,
            58.0,
            30.0,
            5.8,
            2.5,
            "Athena Pro Core 10.2g + Pro Bloom 17.5g / gal · Step EC to 2.8 · Push 30% drybacks for density",
        ),
        make_stage(
            "pm-ripen",
            "W9 · Ripen & Athena Fade",
            57,
            63,
            SteeringMode::Generative,
            6,
            18,
            22.6,
            18.6,
            48.0,
            50.0,
            650.0,
            420.0,
            740.0,
            2.0,
            6.0,
            64.0,
            54.0,
            36.0,
            3.6,
            3.0,
            "Athena Fade 16 mL/gal + Pro Bloom 11g / gal (zero nitrogen) · Cool finish for terpene retention",
        ),
    ];

    // Example per-day hourly override on Day 21 (Heavy Defoliation / Schwazz Recovery Day)
    let mut day21_hours = pm_stages[0].hourly_profile.clone();
    for h in &mut day21_hours {
        if h.lights_on {
            h.ppfd = (h.ppfd * 0.78).round();
            h.temp_c = (h.temp_c - 1.4).max(22.0);
            h.rh_pct = (h.rh_pct + 6.0).min(72.0);
            h.vpd_kpa = calc_vpd(h.temp_c, h.rh_pct);
            h.co2_ppm = 950.0;
        }
        h.dryback_target_pct = 24.0;
    }

    let permanent_marker = StrainRecipe {
        id: "recipe-permanent-marker".into(),
        strain: "Permanent Marker".into(),
        breeder_or_lineage: "Seed Junky · (Biscotti × Jealousy) × Sherb Bx".into(),
        archetype: "Balanced Hybrid · Classic Athena Blueprint".into(),
        substrate: SubstrateProfile::Rockwool,
        total_days: 63,
        athena_line: "Athena Pro Line".into(),
        description: "Flagship 9-week Athena Pro Line Rockwool recipe: aggressive W1–W3 generative stack (34% dryback, 6.2 mS pore EC), full-throttle W4–W6 vegetative bulk (1050 PPFD, 1400 ppm CO₂, 18% dryback), and a cool 22.6°C/18.6°C Athena Fade finish.".into(),
        tags: vec!["Athena Pro".into(), "Rockwool".into(), "63-Day".into(), "Heavy Feeder".into()],
        stages: pm_stages,
        day_overrides: vec![DayHourlyOverride {
            day: 21,
            note: "Day 21 Schwazz / Defoliation Recovery — reduced PPFD (-22%), softer VPD (~1.0 kPa) and gentler 24% dryback to avoid transpiration shock.".into(),
            hours: day21_hours,
        }],
        updated_at: now,
    };

    // 2. Cap Junky (Rockwool · 63 Days · High-Intensity Resin Monster)
    let cap_junky = StrainRecipe {
        id: "recipe-cap-junky".into(),
        strain: "Cap Junky".into(),
        breeder_or_lineage: "Capulator × Seed Junky · Alien Cookies × Kush Mints #11".into(),
        archetype: "High-PPFD Resin Monster · Heavy CO₂".into(),
        substrate: SubstrateProfile::Rockwool,
        total_days: 63,
        athena_line: "Athena Pro Line".into(),
        description: "Engineered for high-metabolism Kush Mints hybrids that thrive under 1150 PPFD and 1450 ppm CO₂ during Weeks 4–6, paired with tight 16% vegetative drybacks and a cold 18.2°C late-flower drop for dense trichome coverage.".into(),
        tags: vec!["Athena Pro".into(), "Rockwool".into(), "High PPFD".into(), "High CO2".into()],
        stages: vec![
            make_stage(
                "cj-stretch",
                "W1–W3 · Generative Stretch",
                1, 21, SteeringMode::Generative, 6, 18,
                28.2, 23.0, 62.0, 59.0, 1350.0, 420.0, 950.0,
                3.0, 5.8, 69.0, 57.0, 32.0, 6.4, 2.2,
                "Athena Pro Core 11.4g + Pro Bloom 19.0g / gal · 3.0 EC · Strong 32% overnight drybacks",
            ),
            make_stage(
                "cj-bulk",
                "W4–W6 · Max-Output Bulk",
                22, 42, SteeringMode::Vegetative, 6, 18,
                27.8, 22.2, 65.0, 58.0, 1450.0, 420.0, 1150.0,
                3.1, 5.8, 71.0, 65.0, 16.0, 5.2, 3.8,
                "Athena Pro Core 11.8g + Pro Bloom 19.6g / gal · 3.1 EC · Tight 16% drybacks to fuel 1150 PPFD",
            ),
            make_stage(
                "cj-stack",
                "W7–W8 · Resin Finish Stack",
                43, 56, SteeringMode::Generative, 6, 18,
                24.8, 19.8, 54.0, 52.0, 950.0, 420.0, 950.0,
                2.7, 5.9, 67.0, 57.0, 32.0, 5.8, 2.5,
                "Athena Pro Core 9.8g + Pro Bloom 17.0g / gal · Step temp down 3°C to protect monoterpenes",
            ),
            make_stage(
                "cj-ripen",
                "W9 · Cold Fade & Color",
                57, 63, SteeringMode::Generative, 6, 18,
                21.8, 18.2, 46.0, 48.0, 600.0, 420.0, 720.0,
                1.9, 6.0, 64.0, 53.0, 38.0, 3.4, 3.0,
                "Athena Fade 18 mL/gal + Pro Bloom 10g / gal · Cold 18.2°C nights for anthocyanin & resin expression",
            ),
        ],
        day_overrides: vec![],
        updated_at: now,
    };

    // 3. Zoap (Rockwool · 63 Days · Terp-Sensitive Exotic)
    let zoap = StrainRecipe {
        id: "recipe-zoap".into(),
        strain: "Zoap".into(),
        breeder_or_lineage: "Deo Farms · Rainbow Sherbet × Pink Guava".into(),
        archetype: "Terp-Sensitive Exotic · Controlled EC".into(),
        substrate: SubstrateProfile::Rockwool,
        total_days: 63,
        athena_line: "Athena Pro Line".into(),
        description: "Tailored for Sherbet/Zkittlez-leaning cultivars sensitive to root-zone salt spikes: runs a moderate 2.7 mS Athena Pro feed, larger 4.0% vegetative P2 shots to hold Pore EC near 4.6 mS, and gentler late-flower PPFD (850→680) to preserve candy/floral volatiles.".into(),
        tags: vec!["Athena Pro".into(), "Rockwool".into(), "Terp-First".into(), "Moderate EC".into()],
        stages: vec![
            make_stage(
                "zp-stretch",
                "W1–W3 · Controlled Stretch",
                1, 21, SteeringMode::Generative, 6, 18,
                27.2, 22.4, 64.0, 60.0, 1200.0, 420.0, 850.0,
                2.7, 5.8, 69.0, 59.0, 28.0, 5.4, 2.5,
                "Athena Pro Core 10.2g + Pro Bloom 17.0g / gal · 2.7 EC · Cap Pore EC ≤ 5.6 to avoid tip burn",
            ),
            make_stage(
                "zp-bulk",
                "W4–W6 · Clean Vegetative Bulk",
                22, 42, SteeringMode::Vegetative, 6, 18,
                26.5, 21.6, 63.0, 58.0, 1300.0, 420.0, 960.0,
                2.7, 5.8, 70.0, 64.0, 16.0, 4.6, 4.0,
                "Athena Pro Core 10.2g + Pro Bloom 17.0g / gal · 4.0% P2 shots maintain 15% runoff and crisp root EC",
            ),
            make_stage(
                "zp-stack",
                "W7–W8 · Terp Preservation Stack",
                43, 56, SteeringMode::Generative, 6, 18,
                24.2, 19.6, 54.0, 52.0, 850.0, 420.0, 850.0,
                2.4, 5.9, 67.0, 58.0, 28.0, 5.0, 2.8,
                "Athena Pro Core 9.0g + Pro Bloom 15.2g / gal · Lower radiant heat (850 PPFD) to lock volatile terps",
            ),
            make_stage(
                "zp-ripen",
                "W9 · Gentle Exotic Fade",
                57, 63, SteeringMode::Generative, 6, 18,
                21.5, 18.0, 48.0, 50.0, 550.0, 420.0, 680.0,
                1.8, 6.0, 64.0, 55.0, 34.0, 3.0, 3.2,
                "Athena Fade 16 mL/gal + Pro Bloom 9g / gal · Clean flush to 3.0 mS Pore EC",
            ),
        ],
        day_overrides: vec![],
        updated_at: now,
    };

    // 4. GMO Cookies (Coco · 70 Days · 10-Week High-Stretch Chem)
    let gmo = StrainRecipe {
        id: "recipe-gmo-cookies".into(),
        strain: "GMO Cookies".into(),
        breeder_or_lineage: "Mamiko Seeds · Chemdog D × Girl Scout Cookies".into(),
        archetype: "10-Week High-Stretch Chem · Coco Steering".into(),
        substrate: SubstrateProfile::Coco,
        total_days: 70,
        athena_line: "Athena Pro Line".into(),
        description: "Extended 10-week (70-day) Coco recipe designed to tame GMO's aggressive 3× stretch using low-DIF W1–W3 climate (26.6°C day / 23.8°C night) and deep 38% generative drybacks before unleashing 4 full weeks of heavy Bulk.".into(),
        tags: vec!["Athena Pro".into(), "Coco".into(), "70-Day".into(), "Stretch Control".into()],
        stages: vec![
            make_stage(
                "gmo-stretch",
                "W1–W3 · Anti-Stretch Generative",
                1, 21, SteeringMode::Generative, 6, 18,
                26.6, 23.8, 60.0, 58.0, 1250.0, 420.0, 920.0,
                3.0, 5.8, 60.0, 48.0, 38.0, 6.5, 2.5,
                "Athena Pro Core 11.4g + Pro Bloom 19.0g / gal · Tight +2.8°C DIF + 38% Coco dryback to stack nodes",
            ),
            make_stage(
                "gmo-bulk",
                "W4–W7 · Extended 4-Week Bulk",
                22, 49, SteeringMode::Vegetative, 6, 18,
                27.4, 22.0, 64.0, 57.0, 1400.0, 420.0, 1050.0,
                3.0, 5.8, 63.0, 56.0, 20.0, 5.2, 4.5,
                "Athena Pro Core 11.4g + Pro Bloom 19.0g / gal · Sustained 4-week vegetative push for foxtail density",
            ),
            make_stage(
                "gmo-stack",
                "W8–W9 · Heavy Chem Ripen",
                50, 63, SteeringMode::Generative, 6, 18,
                24.8, 20.2, 53.0, 52.0, 950.0, 420.0, 900.0,
                2.6, 5.9, 60.0, 50.0, 34.0, 5.6, 3.0,
                "Athena Pro Core 9.5g + Pro Bloom 16.5g / gal · Push dryback to 34% to finish late calyx swell",
            ),
            make_stage(
                "gmo-fade",
                "W10 · Clean 7-Day Fade",
                64, 70, SteeringMode::Generative, 6, 18,
                22.2, 18.8, 46.0, 48.0, 600.0, 420.0, 720.0,
                1.8, 6.0, 57.0, 47.0, 38.0, 3.2, 3.5,
                "Athena Fade 16 mL/gal + Pro Bloom 8g / gal · Zero-N finish for clean burn",
            ),
        ],
        day_overrides: vec![],
        updated_at: now,
    };

    // 5. Gelato 41 (Coco · 56 Days · Athena Blended Line Fast 8-Week Commercial)
    let gelato41 = StrainRecipe {
        id: "recipe-gelato-41".into(),
        strain: "Gelato 41".into(),
        breeder_or_lineage: "Sherbinskis · Sunset Sherbet × Thin Mint GSC".into(),
        archetype: "Fast 8-Week Commercial · Athena Blended".into(),
        substrate: SubstrateProfile::Coco,
        total_days: 56,
        athena_line: "Athena Blended Line".into(),
        description: "Rapid 56-day Coco production schedule built around the Athena Blended Line (Bloom A/B + CaMg + PK + Fade): crisp 18-day stretch, compact 21-day bulk with 15% Coco drybacks, and a cool Week 8 finish for fast canopy turns.".into(),
        tags: vec!["Athena Blended".into(), "Coco".into(), "56-Day".into(), "Fast Turn".into()],
        stages: vec![
            make_stage(
                "g41-stretch",
                "W1–W2.5 · Generative Set",
                1, 18, SteeringMode::Generative, 6, 18,
                27.5, 22.5, 63.0, 60.0, 1250.0, 420.0, 880.0,
                2.6, 5.8, 61.0, 51.0, 30.0, 5.4, 3.0,
                "Athena Blended Bloom A/B 12 mL + CaMg 5 mL + Cleanse 2 mL / gal · 2.6 EC · 5.8 pH",
            ),
            make_stage(
                "g41-bulk",
                "W3–W5 · Vegetative Bulk + PK",
                19, 39, SteeringMode::Vegetative, 6, 18,
                27.0, 21.8, 63.0, 57.0, 1350.0, 420.0, 1000.0,
                2.8, 5.8, 63.0, 57.0, 15.0, 4.8, 4.5,
                "Athena Blended Bloom A/B 12 mL + PK 10 mL + CaMg 5 mL / gal · 2.8 EC · 15% Coco drybacks",
            ),
            make_stage(
                "g41-stack",
                "W6–W7 · Generative Harden",
                40, 49, SteeringMode::Generative, 6, 18,
                24.6, 20.0, 54.0, 52.0, 900.0, 420.0, 900.0,
                2.5, 5.9, 60.0, 51.0, 30.0, 5.2, 3.0,
                "Athena Blended Bloom A/B 10 mL + PK 10 mL + Cleanse 3 mL / gal · Harden colas & tighten RH",
            ),
            make_stage(
                "g41-fade",
                "W8 · Blended Fade Finish",
                50, 56, SteeringMode::Generative, 6, 18,
                22.0, 18.4, 47.0, 49.0, 600.0, 420.0, 700.0,
                1.8, 6.0, 58.0, 48.0, 35.0, 3.2, 3.5,
                "Athena Fade 16 mL + PK 6 mL + Cleanse 5 mL / gal · 1.8 EC · Purple Gelato finish",
            ),
        ],
        day_overrides: vec![],
        updated_at: now,
    };

    vec![permanent_marker, cap_junky, zoap, gmo, gelato41]
}

pub fn ensure_default_recipes_seeded(store: &Store) -> anyhow::Result<()> {
    if store.list_recipes()?.is_empty() {
        for r in default_athena_recipes() {
            store.upsert_recipe(&r)?;
        }
    }
    Ok(())
}
