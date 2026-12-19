//! RackLine mode: the status panel is built from the JSON API of a RackLine
//! status page (`rl status --serve`), read every few seconds.
//!
//! RackLine does the checks (SSH banner, https/http/tcp/ping probes) and already
//! waits for two failed checks in a row before a service goes offline, so the
//! bot only reads `/api/statut.json`, edits the panel and DMs the owner when a
//! service changes state.

use anyhow::{bail, Context as _, Result};
use poise::serenity_prelude::{
    Colour, CreateActionRow, CreateButton, CreateEmbed, CreateEmbedFooter, Timestamp,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;

/// Discord limits.
const FIELD_MAX: usize = 1024;
const FIELDS_MAX: usize = 25;
const EMBED_MAX: usize = 5800;

// ---------------------------------------------------------------- API types
// Only what the panel needs. Unknown keys are ignored and every key has a
// default, so a newer RackLine keeps working.

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Report {
    pub version: String,
    pub titre: String,
    pub sous_titre: String,
    pub genere_a: i64,
    pub intervalle_s: u32,
    pub latence_publiee: bool,
    pub global: Global,
    pub groupes: Vec<Group>,
    pub incidents: Vec<Incident>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Global {
    pub etat: String,
    pub en_ligne: usize,
    pub hors_ligne: usize,
    pub en_attente: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Group {
    pub nom: String,
    pub services: Vec<Service>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Service {
    pub id: String,
    pub nom: String,
    pub groupe: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub etat: String,
    pub depuis: Option<i64>,
    pub verifie_a: Option<i64>,
    pub latence_ms: Option<u32>,
    pub raison: Option<String>,
    pub disponibilite: Uptime,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Uptime {
    pub jour: Option<f64>,
    #[serde(rename = "7j")]
    pub sept_jours: Option<f64>,
    #[serde(rename = "30j")]
    pub trente_jours: Option<f64>,
    pub periode: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Incident {
    pub id: i64,
    pub service: String,
    pub nom: String,
    pub debut: i64,
    pub fin: Option<i64>,
    pub duree_s: i64,
    pub en_cours: bool,
    pub raison: String,
}

impl Report {
    pub fn services(&self) -> impl Iterator<Item = &Service> {
        self.groupes.iter().flat_map(|g| &g.services)
    }
}

// ---------------------------------------------------------------- client

/// What one read of the API gave.
pub enum Fetch {
    Report(Box<Report>),
    /// `503 {"erreur": "premier relevé en cours"}`: RackLine just started.
    Warming,
}

pub struct Client {
    http: reqwest::Client,
    report_url: String,
}

impl Client {
    pub fn new(base: &str) -> Result<Self> {
        let base = base.trim().trim_end_matches('/');
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            bail!("rackline.url must start with http:// or https:// (got `{base}`)");
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent(concat!("StatusDiscordBot/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            http,
            report_url: format!("{base}/api/statut.json"),
        })
    }

    pub async fn fetch(&self) -> Result<Fetch> {
        let resp = self
            .http
            .get(&self.report_url)
            .send()
            .await
            .with_context(|| format!("GET {}", self.report_url))?;
        let status = resp.status();
        if status == reqwest::StatusCode::SERVICE_UNAVAILABLE {
            return Ok(Fetch::Warming);
        }
        if !status.is_success() {
            bail!("GET {}: HTTP {status}", self.report_url);
        }
        let report: Report = resp
            .json()
            .await
            .with_context(|| format!("invalid JSON from {}", self.report_url))?;
        Ok(Fetch::Report(Box::new(report)))
    }
}

// ---------------------------------------------------------------- alerts

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Down {
        nom: String,
        groupe: String,
        raison: Option<String>,
        depuis: Option<i64>,
    },
    Up {
        nom: String,
        groupe: String,
        /// How long the service was offline, when known.
        duree_s: Option<i64>,
    },
}

/// Remembers the state of each service between two reports.
#[derive(Default)]
pub struct Tracker {
    /// id -> (etat, depuis)
    known: HashMap<String, (String, Option<i64>)>,
    seeded: bool,
}

impl Tracker {
    /// Changes since the previous report. The first report only seeds the
    /// tracker: restarting the bot does not resend old alerts.
    pub fn update(&mut self, report: &Report) -> Vec<Change> {
        let mut changes = Vec::new();
        let mut next = HashMap::new();
        for s in report.services() {
            if self.seeded {
                let before = self.known.get(&s.id).map(|(e, _)| e.as_str());
                match (before, s.etat.as_str()) {
                    (Some(b), "hors_ligne") if b != "hors_ligne" => changes.push(Change::Down {
                        nom: s.nom.clone(),
                        groupe: s.groupe.clone(),
                        raison: s.raison.clone(),
                        depuis: s.depuis,
                    }),
                    // A new service that is already offline is reported too.
                    (None, "hors_ligne") => changes.push(Change::Down {
                        nom: s.nom.clone(),
                        groupe: s.groupe.clone(),
                        raison: s.raison.clone(),
                        depuis: s.depuis,
                    }),
                    (Some("hors_ligne"), "en_ligne") => {
                        let down_since = self.known.get(&s.id).and_then(|(_, d)| *d);
                        let duree_s = match (down_since, s.depuis) {
                            (Some(a), Some(b)) if b >= a => Some(b - a),
                            _ => None,
                        };
                        changes.push(Change::Up {
                            nom: s.nom.clone(),
                            groupe: s.groupe.clone(),
                            duree_s,
                        })
                    }
                    _ => {}
                }
            }
            next.insert(s.id.clone(), (s.etat.clone(), s.depuis));
        }
        self.known = next;
        self.seeded = true;
        changes
    }
}

// ---------------------------------------------------------------- panel

/// What the panel shows besides the report itself.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    Ok,
    /// RackLine is up but has not finished its first round of checks.
    Warming,
    /// The API cannot be read since this instant (Unix seconds).
    Down(i64),
}

fn dot(etat: &str) -> &'static str {
    match etat {
        "en_ligne" => "🟢",
        "hors_ligne" => "🔴",
        "en_attente" => "🟡",
        _ => "⚪",
    }
}

fn percent(p: f64) -> String {
    let s = if p >= 99.995 {
        "100".to_string()
    } else {
        format!("{p:.2}")
    };
    format!("{} %", s.replace('.', ","))
}

pub fn duration(secs: i64) -> String {
    let s = secs.max(0);
    let (d, h, m) = (s / 86_400, (s % 86_400) / 3600, (s % 3600) / 60);
    if d > 0 {
        format!("{d} j {h} h")
    } else if h > 0 {
        format!("{h} h {m:02} min")
    } else if m > 0 {
        format!("{m} min")
    } else {
        format!("{s} s")
    }
}

fn service_line(s: &Service, show_latency: bool) -> String {
    let mut parts = vec![format!("{} **{}**", dot(&s.etat), s.nom)];
    match s.etat.as_str() {
        "hors_ligne" => {
            let mut p = "hors ligne".to_string();
            if let Some(d) = s.depuis {
                p.push_str(&format!(" depuis <t:{d}:R>"));
            }
            parts.push(p);
            if let Some(r) = s.raison.as_deref().filter(|r| !r.is_empty()) {
                parts.push(format!("*{r}*"));
            }
        }
        "en_attente" => parts.push("en attente".into()),
        _ => {
            if show_latency {
                if let Some(ms) = s.latence_ms {
                    parts.push(format!("`{ms} ms`"));
                }
            }
        }
    }
    if let Some(p) = s.disponibilite.trente_jours.or(s.disponibilite.periode) {
        parts.push(format!("{} sur 30 j", percent(p)));
    }
    parts.join(" · ")
}

/// Splits lines into chunks that each fit in one embed field.
fn chunks(lines: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for mut line in lines {
        if line.chars().count() > FIELD_MAX {
            line = line.chars().take(FIELD_MAX - 1).collect::<String>() + "…";
        }
        if !cur.is_empty() && cur.len() + 1 + line.len() > FIELD_MAX {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push('\n');
        }
        cur.push_str(&line);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn headline(report: &Report) -> (String, Colour) {
    let g = &report.global;
    match g.etat.as_str() {
        "operationnel" => (
            format!(
                "🟢 **Tous les services sont opérationnels** ({}/{})",
                g.en_ligne, g.total
            ),
            Colour::from_rgb(0x2e, 0xcc, 0x71),
        ),
        "degrade" => (
            format!(
                "🟠 **Service dégradé** : {} hors ligne sur {}",
                g.hors_ligne, g.total
            ),
            Colour::from_rgb(0xf3, 0x9c, 0x12),
        ),
        "panne" => (
            format!("🔴 **Panne** : aucun des {} services ne répond", g.total),
            Colour::from_rgb(0xe7, 0x4c, 0x3c),
        ),
        _ if g.total == 0 => (
            "⚪ Aucun service publié dans RackLine.".into(),
            Colour::from_rgb(0x95, 0xa5, 0xa6),
        ),
        _ => (
            "🟡 **Vérifications en cours…**".into(),
            Colour::from_rgb(0x95, 0xa5, 0xa6),
        ),
    }
}

/// The panel embed. `report` is the last report read (possibly old when the
/// API cannot be reached).
pub fn panel(report: Option<&Report>, link: &Link, page_url: Option<&str>) -> CreateEmbed {
    let grey = Colour::from_rgb(0x95, 0xa5, 0xa6);
    let mut embed = CreateEmbed::new();
    if let Some(url) = page_url {
        embed = embed.url(url);
    }

    let Some(report) = report else {
        let (title, text) = match link {
            Link::Down(since) => (
                "Statut des services",
                format!("⚠️ L'API RackLine ne répond pas (depuis <t:{since}:R>)."),
            ),
            _ => (
                "Statut des services",
                "⏳ Premier relevé de RackLine en cours…".to_string(),
            ),
        };
        return embed.title(title).description(text).colour(grey);
    };

    let title = if report.titre.trim().is_empty() {
        "Statut des services"
    } else {
        report.titre.trim()
    };
    let (mut desc, mut colour) = headline(report);
    if !report.sous_titre.trim().is_empty() {
        desc = format!("*{}*\n\n{desc}", report.sous_titre.trim());
    }
    match link {
        Link::Ok => desc.push_str(&format!("\nMis à jour <t:{}:R>", report.genere_a)),
        Link::Warming => desc.push_str("\n⏳ RackLine redémarre : premier relevé en cours…"),
        Link::Down(since) => {
            colour = grey;
            desc.push_str(&format!(
                "\n⚠️ L'API RackLine ne répond plus depuis <t:{since}:R>. Dernières données : <t:{}:R>",
                report.genere_a
            ));
        }
    }
    embed = embed.title(title).description(&desc).colour(colour);
    let mut size = title.len() + desc.len();
    let mut fields = 0;

    // Incidents in progress first: that is what people come for.
    let open: Vec<String> = report
        .incidents
        .iter()
        .filter(|i| i.en_cours)
        .map(|i| {
            let mut l = format!("🔴 **{}** depuis <t:{}:R>", i.nom, i.debut);
            if !i.raison.is_empty() {
                l.push_str(&format!(" · *{}*", i.raison));
            }
            l
        })
        .collect();

    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    if !open.is_empty() {
        sections.push(("Incidents en cours".into(), open));
    }
    for g in &report.groupes {
        let lines = g
            .services
            .iter()
            .map(|s| service_line(s, report.latence_publiee))
            .collect();
        sections.push((g.nom.clone(), lines));
    }

    'outer: for (name, lines) in sections {
        for (i, value) in chunks(lines).into_iter().enumerate() {
            let name = if i == 0 {
                name.clone()
            } else {
                format!("{name} (suite)")
            };
            let name: String = name.chars().take(256).collect();
            if fields + 1 >= FIELDS_MAX || size + name.len() + value.len() > EMBED_MAX {
                embed = embed.field(
                    "…",
                    "Trop de services pour un seul message : voir la page de statut.",
                    false,
                );
                break 'outer;
            }
            size += name.len() + value.len();
            fields += 1;
            embed = embed.field(name, value, false);
        }
    }

    let mut footer = String::from("RackLine");
    if !report.version.is_empty() {
        footer.push_str(&format!(" {}", report.version));
    }
    if report.intervalle_s > 0 {
        footer.push_str(&format!(
            " · vérification toutes les {} s",
            report.intervalle_s
        ));
    }
    embed = embed.footer(CreateEmbedFooter::new(footer));
    if let Ok(ts) = Timestamp::from_unix_timestamp(report.genere_a) {
        embed = embed.timestamp(ts);
    }
    embed
}

/// The "Page de statut" link button under the panel.
pub fn buttons(page_url: Option<&str>) -> Vec<CreateActionRow> {
    match page_url {
        Some(url) => vec![CreateActionRow::Buttons(vec![CreateButton::new_link(url)
            .label("Page de statut")
            .emoji('🌐')])],
        None => Vec::new(),
    }
}

// ---------------------------------------------------------------- DMs

pub fn alert(change: &Change) -> CreateEmbed {
    match change {
        Change::Down {
            nom,
            groupe,
            raison,
            depuis,
        } => {
            let mut d = format!("**{nom}** ({groupe}) est **hors ligne**.");
            if let Some(r) = raison.as_deref().filter(|r| !r.is_empty()) {
                d.push_str(&format!("\nRaison : *{r}*"));
            }
            if let Some(t) = depuis {
                d.push_str(&format!("\nDepuis <t:{t}:R>"));
            }
            CreateEmbed::new()
                .title("🔴 Service hors ligne")
                .description(d)
                .colour(Colour::RED)
        }
        Change::Up {
            nom,
            groupe,
            duree_s,
        } => {
            let mut d = format!("**{nom}** ({groupe}) est de nouveau **en ligne**.");
            if let Some(s) = duree_s {
                d.push_str(&format!("\nIndisponible pendant {}", duration(*s)));
            }
            CreateEmbed::new()
                .title("🟢 Service rétabli")
                .description(d)
                .colour(Colour::DARK_GREEN)
        }
    }
}

pub fn api_alert(down: bool, err: &str) -> CreateEmbed {
    if down {
        CreateEmbed::new()
            .title("⚠️ API RackLine injoignable")
            .description(format!(
                "Le panel n'est plus mis à jour.\n```\n{}\n```",
                err.chars().take(1500).collect::<String>()
            ))
            .colour(Colour::ORANGE)
    } else {
        CreateEmbed::new()
            .title("✅ API RackLine joignable")
            .description("Le panel est de nouveau à jour.")
            .colour(Colour::DARK_GREEN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "version": "1.7.23",
      "titre": "Statut zerbaib.fr",
      "sous_titre": "Infrastructure et services",
      "genere_a": 1797634800,
      "intervalle_s": 60,
      "historique_jours": 90,
      "latence_publiee": true,
      "incidents_affiches": 10,
      "global": { "etat": "degrade", "en_ligne": 1, "hors_ligne": 1, "en_attente": 0, "total": 2 },
      "groupes": [
        { "nom": "Infrastructure", "services": [
          { "id": "h12", "nom": "Proxmox 2", "groupe": "Infrastructure", "type": "proxmox",
            "etat": "hors_ligne", "depuis": 1797633660, "verifie_a": 1797634800, "latence_ms": null,
            "raison": "délai dépassé",
            "disponibilite": { "jour": 97.9, "7j": 99.7, "30j": 99.92, "periode": 99.71 },
            "jours": [ { "date": "2026-12-18", "verifications": 1440, "reussies": 1410,
                         "disponibilite": 97.92, "latence_moy_ms": 1, "incidents": 1 } ] },
          { "id": "s3", "nom": "Site", "groupe": "Infrastructure", "type": "https",
            "etat": "en_ligne", "depuis": 1797600000, "verifie_a": 1797634800, "latence_ms": 42,
            "raison": null,
            "disponibilite": { "jour": 100.0, "7j": 100.0, "30j": 100.0, "periode": 100.0 },
            "jours": [] }
        ] }
      ],
      "incidents": [
        { "id": 4, "service": "h12", "nom": "Proxmox 2", "debut": 1797633660, "fin": null,
          "duree_s": 1140, "en_cours": true, "raison": "délai dépassé" }
      ]
    }"#;

    fn sample() -> Report {
        serde_json::from_str(SAMPLE).unwrap()
    }

    #[test]
    fn parses_the_documented_report() {
        let r = sample();
        assert_eq!(r.global.etat, "degrade");
        assert_eq!(r.services().count(), 2);
        assert_eq!(
            r.groupes[0].services[0].disponibilite.trente_jours,
            Some(99.92)
        );
        assert!(r.incidents[0].en_cours);
    }

    #[test]
    fn tolerates_missing_and_extra_keys() {
        let r: Report =
            serde_json::from_str(r#"{"global":{"etat":"inconnu"},"nouveau":1}"#).unwrap();
        assert_eq!(r.global.total, 0);
        assert!(r.groupes.is_empty());
    }

    #[test]
    fn tracker_seeds_then_reports_changes() {
        let mut t = Tracker::default();
        let mut r = sample();
        assert!(t.update(&r).is_empty(), "first report only seeds");

        // Site goes down.
        let site = &mut r.groupes[0].services[1];
        site.etat = "hors_ligne".into();
        site.depuis = Some(1797635000);
        let c = t.update(&r);
        assert!(matches!(&c[..], [Change::Down { nom, .. }] if nom == "Site"));

        // Same report again: nothing new.
        assert!(t.update(&r).is_empty());

        // Site comes back 300 s later.
        let site = &mut r.groupes[0].services[1];
        site.etat = "en_ligne".into();
        site.depuis = Some(1797635300);
        let c = t.update(&r);
        assert_eq!(
            c,
            vec![Change::Up {
                nom: "Site".into(),
                groupe: "Infrastructure".into(),
                duree_s: Some(300)
            }]
        );
    }

    #[test]
    fn pending_is_not_an_alert() {
        let mut t = Tracker::default();
        let mut r = sample();
        t.update(&r);
        r.groupes[0].services[1].etat = "en_attente".into();
        assert!(t.update(&r).is_empty());
    }

    #[test]
    fn chunks_fit_in_fields() {
        let lines: Vec<String> = (0..100)
            .map(|i| format!("🟢 **service {i}** · `12 ms`"))
            .collect();
        let c = chunks(lines);
        assert!(c.len() > 1);
        assert!(c.iter().all(|v| v.len() <= FIELD_MAX));
    }

    #[test]
    fn formats() {
        assert_eq!(percent(99.92), "99,92 %");
        assert_eq!(percent(100.0), "100 %");
        assert_eq!(duration(300), "5 min");
        assert_eq!(duration(3_900), "1 h 05 min");
        assert_eq!(duration(90_000), "1 j 1 h");
        let r = sample();
        let line = service_line(&r.groupes[0].services[0], true);
        assert!(line.contains("hors ligne depuis <t:1797633660:R>"));
        assert!(line.contains("délai dépassé"));
        let line = service_line(&r.groupes[0].services[1], true);
        assert!(line.contains("`42 ms`") && line.contains("100 % sur 30 j"));
    }

    #[test]
    fn rejects_bad_url() {
        assert!(Client::new("status.zerbaib.fr").is_err());
        assert!(Client::new("https://status.zerbaib.fr/").is_ok());
    }
}
