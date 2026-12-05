import type { HourlySetpoint, RecipeStage, SteeringMode, StrainRecipe } from "./types";

export function calcVpd(tempC: number, rhPct: number): number {
  const rh = Math.max(10, Math.min(99, rhPct));
  const svp = 0.6108 * Math.exp((17.27 * tempC) / (tempC + 237.3));
  return Number(Math.max(0, svp * (1 - rh / 100)).toFixed(2));
}

export function calcLeafVpd(airTempC: number, leafTempC: number, rhPct: number): number {
  const rh = Math.max(10, Math.min(99, rhPct));
  const avp = 0.6108 * Math.exp((17.27 * airTempC) / (airTempC + 237.3)) * (rh / 100);
  const leafSvp = 0.6108 * Math.exp((17.27 * leafTempC) / (leafTempC + 237.3));
  return Number(Math.max(0, leafSvp - avp).toFixed(2));
}

export function calcDewPoint(tempC: number, rhPct: number): number {
  const rh = Math.max(10, Math.min(100, rhPct));
  const a = 17.27;
  const b = 237.7;
  const alpha = (a * tempC) / (b + tempC) + Math.log(rh / 100);
  return Number(((b * alpha) / (a - alpha)).toFixed(1));
}

export function calcDli(ppfd: number, photoHours: number): number {
  return Number(((Math.max(0, ppfd) * Math.max(0, Math.min(24, photoHours)) * 3600) / 1_000_000).toFixed(1));
}

function isLit(h: number, onH: number, offH: number): boolean {
  if (onH < offH) return h >= onH && h < offH;
  if (onH > offH) return h >= onH || h < offH;
  return true;
}

export function buildStageHourlyProfile(stage: RecipeStage): HourlySetpoint[] {
  const onH = ((stage.lights_on_hour % 24) + 24) % 24;
  const offH = ((stage.lights_off_hour % 24) + 24) % 24;
  const sr = Math.min(3, Math.max(0, stage.sunrise_ramp_h));
  const ss = Math.min(3, Math.max(0, stage.sunset_ramp_h));

  return Array.from({ length: 24 }, (_, h) => {
    const lit = isLit(h, onH, offH);
    const hrsSinceOn = ((h - onH) % 24 + 24) % 24;
    const hrsUntilOff = ((offH - h) % 24 + 24) % 24;

    let ppfd = 0;
    let tempC = stage.night_temp_c;
    let rhPct = stage.night_rh_pct;
    let co2Ppm = stage.night_co2_ppm;

    if (!lit) {
      const hrsSinceOff = ((h - offH) % 24 + 24) % 24;
      tempC = hrsSinceOff === 0 ? stage.day_temp_c * 0.35 + stage.night_temp_c * 0.65 : stage.night_temp_c;
    } else if (sr > 0 && hrsSinceOn < sr) {
      const f = (hrsSinceOn + 0.55) / (sr + 0.35);
      ppfd = stage.target_ppfd * f;
      tempC = stage.night_temp_c + (stage.day_temp_c - stage.night_temp_c) * f;
      rhPct = stage.night_rh_pct + (stage.day_rh_pct - stage.night_rh_pct) * f;
      co2Ppm = stage.night_co2_ppm + (stage.day_co2_ppm - stage.night_co2_ppm) * f;
    } else if (ss > 0 && hrsUntilOff <= ss) {
      const f = hrsUntilOff / (ss + 0.45);
      ppfd = stage.target_ppfd * f;
      tempC = stage.night_temp_c + (stage.day_temp_c - stage.night_temp_c) * (0.45 + 0.55 * f);
      rhPct = stage.night_rh_pct + (stage.day_rh_pct - stage.night_rh_pct) * (0.45 + 0.55 * f);
      co2Ppm = stage.night_co2_ppm + (stage.day_co2_ppm - stage.night_co2_ppm) * f;
    } else {
      ppfd = stage.target_ppfd;
      tempC = stage.day_temp_c;
      rhPct = stage.day_rh_pct;
      co2Ppm = stage.day_co2_ppm;
    }

    const t = Number(tempC.toFixed(1));
    const r = Number(rhPct.toFixed(1));
    return {
      hour: h,
      lights_on: lit,
      ppfd: Math.round(ppfd),
      temp_c: t,
      rh_pct: r,
      vpd_kpa: calcVpd(t, r),
      co2_ppm: Math.round(co2Ppm),
      feed_ec: stage.feed_ec,
      feed_ph: stage.feed_ph,
      p1_target_vwc: stage.p1_target_vwc,
      p2_threshold_vwc: stage.p2_threshold_vwc,
      dryback_target_pct: stage.dryback_target_pct,
      pore_ec_target: stage.pore_ec_target,
      p2_shot_size_pct: stage.p2_shot_size_pct,
      steering_mode: stage.steering_mode,
    };
  });
}

function makeStage(
  id: string,
  name: string,
  start_day: number,
  end_day: number,
  steering_mode: SteeringMode,
  day_temp_c: number,
  night_temp_c: number,
  day_rh_pct: number,
  night_rh_pct: number,
  day_co2_ppm: number,
  target_ppfd: number,
  feed_ec: number,
  feed_ph: number,
  p1_target_vwc: number,
  p2_threshold_vwc: number,
  dryback_target_pct: number,
  pore_ec_target: number,
  p2_shot_size_pct: number,
  athena_formula_note: string,
): RecipeStage {
  const s: RecipeStage = {
    id,
    name,
    start_day,
    end_day,
    steering_mode,
    lights_on_hour: 6,
    lights_off_hour: 18,
    sunrise_ramp_h: 1,
    sunset_ramp_h: 1,
    day_temp_c,
    night_temp_c,
    day_rh_pct,
    night_rh_pct,
    day_vpd_kpa: calcVpd(day_temp_c, day_rh_pct),
    night_vpd_kpa: calcVpd(night_temp_c, night_rh_pct),
    day_co2_ppm,
    night_co2_ppm: 420,
    target_ppfd,
    feed_ec,
    feed_ph,
    p1_target_vwc,
    p2_threshold_vwc,
    dryback_target_pct,
    pore_ec_target,
    p2_shot_size_pct,
    athena_formula_note,
    hourly_profile: [],
  };
  s.hourly_profile = buildStageHourlyProfile(s);
  return s;
}

export function buildDefaultAthenaRecipes(): StrainRecipe[] {
  const now = new Date().toISOString();

  const pmStages = [
    makeStage("pm-stretch", "W1–W3 · Generative Stretch", 1, 21, "generative", 28.0, 22.8, 63, 60, 1300, 900, 3.0, 5.8, 68, 56, 34, 6.2, 2.2, "Athena Pro Core 11.4g + Pro Bloom 19.0g / gal + Cleanse 2 mL/gal · 3.0 EC · 5.8 pH"),
    makeStage("pm-bulk", "W4–W6 · Vegetative Bulk", 22, 42, "vegetative", 27.2, 22.0, 64, 58, 1400, 1050, 3.0, 5.8, 70, 64, 18, 5.0, 3.5, "Athena Pro Core 11.4g + Pro Bloom 19.0g / gal · 3.0 EC · 10–15% runoff"),
    makeStage("pm-stack", "W7–W8 · Generative Stack", 43, 56, "generative", 25.4, 20.4, 56, 54, 1000, 920, 2.8, 5.9, 67, 58, 30, 5.8, 2.5, "Athena Pro Core 10.2g + Pro Bloom 17.5g / gal · Step EC to 2.8 · 30% drybacks"),
    makeStage("pm-ripen", "W9 · Ripen & Athena Fade", 57, 63, "generative", 22.6, 18.6, 48, 50, 650, 740, 2.0, 6.0, 64, 54, 36, 3.6, 3.0, "Athena Fade 16 mL/gal + Pro Bloom 11g / gal (zero N) · Cool terpene finish"),
  ];

  const day21Hours = pmStages[0].hourly_profile.map((h) => {
    if (!h.lights_on) return { ...h, dryback_target_pct: 24 };
    const t = Number(Math.max(22, h.temp_c - 1.4).toFixed(1));
    const rh = Math.min(72, h.rh_pct + 6);
    return {
      ...h,
      ppfd: Math.round(h.ppfd * 0.78),
      temp_c: t,
      rh_pct: rh,
      vpd_kpa: calcVpd(t, rh),
      co2_ppm: 950,
      dryback_target_pct: 24,
    };
  });

  return [
    {
      id: "recipe-permanent-marker",
      strain: "Permanent Marker",
      breeder_or_lineage: "Seed Junky · (Biscotti × Jealousy) × Sherb Bx",
      archetype: "Balanced Hybrid · Classic Athena Blueprint",
      substrate: "rockwool",
      total_days: 63,
      athena_line: "Athena Pro Line",
      description: "Flagship 9-week Athena Pro Line Rockwool recipe: W1–W3 generative stack (34% dryback, 6.2 mS pore EC), full-throttle W4–W6 bulk (1050 PPFD, 1400 ppm CO₂, 18% dryback), and cool 22.6°C/18.6°C Athena Fade finish.",
      tags: ["Athena Pro", "Rockwool", "63-Day", "Heavy Feeder"],
      stages: pmStages,
      day_overrides: [
        {
          day: 21,
          note: "Day 21 Schwazz / Defoliation Recovery — reduced PPFD (-22%), softer VPD (~1.0 kPa) and gentler 24% dryback.",
          hours: day21Hours,
        },
      ],
      updated_at: now,
    },
    {
      id: "recipe-cap-junky",
      strain: "Cap Junky",
      breeder_or_lineage: "Capulator × Seed Junky · Alien Cookies × Kush Mints #11",
      archetype: "High-PPFD Resin Monster · Heavy CO₂",
      substrate: "rockwool",
      total_days: 63,
      athena_line: "Athena Pro Line",
      description: "Engineered for high-metabolism Kush Mints hybrids that thrive under 1150 PPFD and 1450 ppm CO₂ during Weeks 4–6, paired with tight 16% vegetative drybacks and a cold 18.2°C late-flower drop.",
      tags: ["Athena Pro", "Rockwool", "High PPFD", "High CO2"],
      stages: [
        makeStage("cj-stretch", "W1–W3 · Generative Stretch", 1, 21, "generative", 28.2, 23.0, 62, 59, 1350, 950, 3.0, 5.8, 69, 57, 32, 6.4, 2.2, "Athena Pro Core 11.4g + Pro Bloom 19.0g / gal · 3.0 EC · Strong 32% overnight drybacks"),
        makeStage("cj-bulk", "W4–W6 · Max-Output Bulk", 22, 42, "vegetative", 27.8, 22.2, 65, 58, 1450, 1150, 3.1, 5.8, 71, 65, 16, 5.2, 3.8, "Athena Pro Core 11.8g + Pro Bloom 19.6g / gal · 3.1 EC · Tight 16% drybacks for 1150 PPFD"),
        makeStage("cj-stack", "W7–W8 · Resin Finish Stack", 43, 56, "generative", 24.8, 19.8, 54, 52, 950, 950, 2.7, 5.9, 67, 57, 32, 5.8, 2.5, "Athena Pro Core 9.8g + Pro Bloom 17.0g / gal · Step temp down 3°C to protect monoterpenes"),
        makeStage("cj-ripen", "W9 · Cold Fade & Color", 57, 63, "generative", 21.8, 18.2, 46, 48, 600, 720, 1.9, 6.0, 64, 53, 38, 3.4, 3.0, "Athena Fade 18 mL/gal + Pro Bloom 10g / gal · Cold 18.2°C nights for color & frost"),
      ],
      day_overrides: [],
      updated_at: now,
    },
    {
      id: "recipe-zoap",
      strain: "Zoap",
      breeder_or_lineage: "Deo Farms · Rainbow Sherbet × Pink Guava",
      archetype: "Terp-Sensitive Exotic · Controlled EC",
      substrate: "rockwool",
      total_days: 63,
      athena_line: "Athena Pro Line",
      description: "Tailored for Sherbet/Zkittlez-leaning cultivars sensitive to root-zone salt spikes: moderate 2.7 mS Athena Pro feed, 4.0% vegetative P2 shots holding Pore EC near 4.6 mS, and gentle late PPFD (850→680).",
      tags: ["Athena Pro", "Rockwool", "Terp-First", "Moderate EC"],
      stages: [
        makeStage("zp-stretch", "W1–W3 · Controlled Stretch", 1, 21, "generative", 27.2, 22.4, 64, 60, 1200, 850, 2.7, 5.8, 69, 59, 28, 5.4, 2.5, "Athena Pro Core 10.2g + Pro Bloom 17.0g / gal · 2.7 EC · Cap Pore EC ≤ 5.6"),
        makeStage("zp-bulk", "W4–W6 · Clean Vegetative Bulk", 22, 42, "vegetative", 26.5, 21.6, 63, 58, 1300, 960, 2.7, 5.8, 70, 64, 16, 4.6, 4.0, "Athena Pro Core 10.2g + Pro Bloom 17.0g / gal · 4.0% P2 shots maintain 15% runoff"),
        makeStage("zp-stack", "W7–W8 · Terp Preservation Stack", 43, 56, "generative", 24.2, 19.6, 54, 52, 850, 850, 2.4, 5.9, 67, 58, 28, 5.0, 2.8, "Athena Pro Core 9.0g + Pro Bloom 15.2g / gal · Lower radiant heat (850 PPFD)"),
        makeStage("zp-ripen", "W9 · Gentle Exotic Fade", 57, 63, "generative", 21.5, 18.0, 48, 50, 550, 680, 1.8, 6.0, 64, 55, 34, 3.0, 3.2, "Athena Fade 16 mL/gal + Pro Bloom 9g / gal · Clean flush to 3.0 mS Pore EC"),
      ],
      day_overrides: [],
      updated_at: now,
    },
    {
      id: "recipe-gmo-cookies",
      strain: "GMO Cookies",
      breeder_or_lineage: "Mamiko Seeds · Chemdog D × Girl Scout Cookies",
      archetype: "10-Week High-Stretch Chem · Coco Steering",
      substrate: "coco",
      total_days: 70,
      athena_line: "Athena Pro Line",
      description: "Extended 10-week (70-day) Coco recipe designed to tame GMO's aggressive 3× stretch using low-DIF W1–W3 climate (26.6°C day / 23.8°C night) and deep 38% generative drybacks before 4 full weeks of Bulk.",
      tags: ["Athena Pro", "Coco", "70-Day", "Stretch Control"],
      stages: [
        makeStage("gmo-stretch", "W1–W3 · Anti-Stretch Generative", 1, 21, "generative", 26.6, 23.8, 60, 58, 1250, 920, 3.0, 5.8, 60, 48, 38, 6.5, 2.5, "Athena Pro Core 11.4g + Pro Bloom 19.0g / gal · Tight +2.8°C DIF + 38% Coco dryback"),
        makeStage("gmo-bulk", "W4–W7 · Extended 4-Week Bulk", 22, 49, "vegetative", 27.4, 22.0, 64, 57, 1400, 1050, 3.0, 5.8, 63, 56, 20, 5.2, 4.5, "Athena Pro Core 11.4g + Pro Bloom 19.0g / gal · Sustained 4-week vegetative push"),
        makeStage("gmo-stack", "W8–W9 · Heavy Chem Ripen", 50, 63, "generative", 24.8, 20.2, 53, 52, 950, 900, 2.6, 5.9, 60, 50, 34, 5.6, 3.0, "Athena Pro Core 9.5g + Pro Bloom 16.5g / gal · 34% dryback for late calyx swell"),
        makeStage("gmo-fade", "W10 · Clean 7-Day Fade", 64, 70, "generative", 22.2, 18.8, 46, 48, 600, 720, 1.8, 6.0, 57, 47, 38, 3.2, 3.5, "Athena Fade 16 mL/gal + Pro Bloom 8g / gal · Zero-N finish"),
      ],
      day_overrides: [],
      updated_at: now,
    },
    {
      id: "recipe-gelato-41",
      strain: "Gelato 41",
      breeder_or_lineage: "Sherbinskis · Sunset Sherbet × Thin Mint GSC",
      archetype: "Fast 8-Week Commercial · Athena Blended",
      substrate: "coco",
      total_days: 56,
      athena_line: "Athena Blended Line",
      description: "Rapid 56-day Coco schedule built around the Athena Blended Line (Bloom A/B + CaMg + PK + Fade): crisp 18-day stretch, 21-day bulk with 15% Coco drybacks, and a cool Week 8 finish for fast turns.",
      tags: ["Athena Blended", "Coco", "56-Day", "Fast Turn"],
      stages: [
        makeStage("g41-stretch", "W1–W2.5 · Generative Set", 1, 18, "generative", 27.5, 22.5, 63, 60, 1250, 880, 2.6, 5.8, 61, 51, 30, 5.4, 3.0, "Athena Blended Bloom A/B 12 mL + CaMg 5 mL + Cleanse 2 mL / gal · 2.6 EC"),
        makeStage("g41-bulk", "W3–W5 · Vegetative Bulk + PK", 19, 39, "vegetative", 27.0, 21.8, 63, 57, 1350, 1000, 2.8, 5.8, 63, 57, 15, 4.8, 4.5, "Athena Blended Bloom A/B 12 mL + PK 10 mL + CaMg 5 mL / gal · 2.8 EC · 15% dryback"),
        makeStage("g41-stack", "W6–W7 · Generative Harden", 40, 49, "generative", 24.6, 20.0, 54, 52, 900, 900, 2.5, 5.9, 60, 51, 30, 5.2, 3.0, "Athena Blended Bloom A/B 10 mL + PK 10 mL + Cleanse 3 mL / gal · Tighten RH"),
        makeStage("g41-fade", "W8 · Blended Fade Finish", 50, 56, "generative", 22.0, 18.4, 47, 49, 600, 700, 1.8, 6.0, 58, 48, 35, 3.2, 3.5, "Athena Fade 16 mL + PK 6 mL + Cleanse 5 mL / gal · 1.8 EC · Purple Gelato finish"),
      ],
      day_overrides: [],
      updated_at: now,
    },
  ];
}
