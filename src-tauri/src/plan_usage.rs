//! Leitura do consumo real do plano, publicado pelo app desktop do Claude.
//!
//! O app desktop mantém um histórico local em
//! `%APPDATA%\Claude\plan-usage-history.json`, amostrado a cada ~5 minutos:
//!
//! ```json
//! {"version":2,"samples":[{"t":1785412741000,"org":"…","u":{"fh":25,"sd":17}}]}
//! ```
//!
//! * `fh` — percentual usado da janela rolante de 5h ("Sessão atual" no painel)
//! * `sd` — percentual usado do limite de 7 dias ("Todos os modelos")
//! * `xu` — uso extra (overage), quando existe
//!
//! É a única fonte local do consumo **real** — a contagem de tokens deste app é
//! uma aproximação, e só enxerga o Claude Code. Este arquivo cobre a conta
//! inteira (chat, Cowork e Code).
//!
//! O formato não é documentado. Tudo aqui é defensivo: qualquer surpresa vira
//! `None` e o dashboard simplesmente cai de volta na contagem de tokens.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// A amostragem é de ~5 min; acima disso o app desktop provavelmente está
/// fechado e o número está velho.
const STALE_AFTER_MINUTES: i64 = 12;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanUsage {
    /// Percentual da janela de 5h já consumido.
    pub five_hour_percent: u16,
    /// Percentual do limite de 7 dias já consumido.
    pub seven_day_percent: u16,
    /// Uso extra além do plano, quando o campo existe.
    pub extra_percent: Option<u16>,
    /// Quando o app desktop coletou esta amostra.
    pub sampled_at: String,
    /// `true` quando a amostra é velha demais para ser confiável.
    pub stale: bool,
    /// Última vez que a janela zerou (transição de >0 para 0), se observada.
    pub last_reset_at: Option<String>,
}

#[derive(Deserialize)]
struct History {
    #[serde(default)]
    samples: Vec<Sample>,
}

#[derive(Deserialize)]
struct Sample {
    /// Epoch em milissegundos.
    t: i64,
    #[serde(default)]
    u: Option<Buckets>,
}

#[derive(Deserialize, Default)]
struct Buckets {
    #[serde(default)]
    fh: Option<u16>,
    #[serde(default)]
    sd: Option<u16>,
    #[serde(default)]
    xu: Option<u16>,
}

/// Caminho do histórico mantido pelo app desktop.
pub fn history_path() -> Option<PathBuf> {
    // No Windows `config_dir()` é o %APPDATA% roaming, que é onde o app grava.
    dirs::config_dir().map(|d| d.join("Claude").join("plan-usage-history.json"))
}

/// Lê a amostra mais recente. `None` se o arquivo não existe, está vazio ou
/// mudou de formato.
pub fn read(path: &Path, now: DateTime<Utc>) -> Option<PlanUsage> {
    let raw = std::fs::read_to_string(path).ok()?;
    parse(&raw, now)
}

fn parse(raw: &str, now: DateTime<Utc>) -> Option<PlanUsage> {
    let history: History = serde_json::from_str(raw).ok()?;

    // As amostras vêm em ordem cronológica, mas não custa não depender disso.
    let latest = history
        .samples
        .iter()
        .filter(|s| s.u.is_some())
        .max_by_key(|s| s.t)?;

    let buckets = latest.u.as_ref()?;
    let sampled_at = DateTime::from_timestamp_millis(latest.t)?;

    // Última transição de "tinha uso" para "zerado" — o reset mais recente que
    // o app desktop chegou a observar.
    let mut last_reset_at = None;
    let mut previous: Option<(i64, u16)> = None;
    let mut ordered: Vec<&Sample> = history.samples.iter().filter(|s| s.u.is_some()).collect();
    ordered.sort_by_key(|s| s.t);
    for sample in ordered {
        let current = sample.u.as_ref().and_then(|u| u.fh).unwrap_or(0);
        if let Some((_, before)) = previous {
            if before > 0 && current == 0 {
                last_reset_at = DateTime::from_timestamp_millis(sample.t);
            }
        }
        previous = Some((sample.t, current));
    }

    Some(PlanUsage {
        five_hour_percent: buckets.fh.unwrap_or(0),
        seven_day_percent: buckets.sd.unwrap_or(0),
        extra_percent: buckets.xu,
        sampled_at: sampled_at.to_rfc3339(),
        stale: now - sampled_at > Duration::minutes(STALE_AFTER_MINUTES),
        last_reset_at: last_reset_at.map(|t| t.to_rfc3339()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(offset_minutes: i64, fh: u16, sd: u16, now: DateTime<Utc>) -> String {
        let t = (now - Duration::minutes(offset_minutes)).timestamp_millis();
        format!(r#"{{"t":{t},"org":"org-1","u":{{"fh":{fh},"sd":{sd}}}}}"#)
    }

    fn history(now: DateTime<Utc>, samples: &[String]) -> String {
        format!(r#"{{"version":2,"samples":[{}]}}"#, samples.join(","))
        .replace("NOW", &now.to_rfc3339())
    }

    #[test]
    fn reads_the_latest_sample() {
        let now = Utc::now();
        let raw = history(
            now,
            &[
                sample(15, 14, 16, now),
                sample(10, 24, 17, now),
                sample(2, 25, 17, now),
            ],
        );

        let usage = parse(&raw, now).unwrap();
        assert_eq!(usage.five_hour_percent, 25);
        assert_eq!(usage.seven_day_percent, 17);
        assert_eq!(usage.extra_percent, None);
        assert!(!usage.stale);
    }

    #[test]
    fn marks_old_samples_as_stale() {
        let now = Utc::now();
        let raw = history(now, &[sample(90, 81, 20, now)]);
        let usage = parse(&raw, now).unwrap();
        assert!(usage.stale, "app desktop fechado deixa o número velho");
        assert_eq!(usage.five_hour_percent, 81);
    }

    #[test]
    fn detects_the_last_window_reset() {
        let now = Utc::now();
        let raw = history(
            now,
            &[
                sample(120, 70, 20, now),
                sample(115, 81, 20, now),
                // Zerou aqui: a janela de 5h reiniciou.
                sample(60, 0, 20, now),
                sample(30, 11, 21, now),
                sample(5, 25, 21, now),
            ],
        );

        let usage = parse(&raw, now).unwrap();
        let reset = DateTime::parse_from_rfc3339(usage.last_reset_at.as_deref().unwrap()).unwrap();
        assert_eq!((now - reset.with_timezone(&Utc)).num_minutes(), 60);
        assert_eq!(usage.five_hour_percent, 25);
    }

    #[test]
    fn captures_extra_usage_when_present() {
        let now = Utc::now();
        let t = now.timestamp_millis();
        let raw = format!(r#"{{"version":2,"samples":[{{"t":{t},"u":{{"fh":5,"sd":9,"xu":3}}}}]}}"#);
        let usage = parse(&raw, now).unwrap();
        assert_eq!(usage.extra_percent, Some(3));
    }

    #[test]
    fn tolerates_unknown_and_broken_shapes() {
        let now = Utc::now();
        // Sem amostras, amostra sem `u`, JSON inválido, formato futuro.
        assert!(parse(r#"{"version":2,"samples":[]}"#, now).is_none());
        assert!(parse(r#"{"version":9,"samples":[{"t":1}]}"#, now).is_none());
        assert!(parse("nao é json", now).is_none());
        assert!(parse("{}", now).is_none());

        // Campos novos e desconhecidos não podem derrubar o parse.
        let t = now.timestamp_millis();
        let raw = format!(
            r#"{{"version":3,"extra":true,"samples":[{{"t":{t},"org":"o","novo":1,"u":{{"fh":7,"sd":8,"futuro":42}}}}]}}"#
        );
        assert_eq!(parse(&raw, now).unwrap().five_hour_percent, 7);
    }
}
