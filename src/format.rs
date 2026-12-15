//! Shared text helpers: the one XML/HTML escaper every SVG/HTML writer in the
//! crate uses, and the KPI / table number formatter shared with the browser
//! (exported to wasm as `format_number`, so `web/app.js` and the headless
//! renderer print identical numbers).

use crate::MetricFmt;

/// Number/date conventions of a dashboard locale (`::LOCALE 'de-DE'` or the
/// theme's `locale` token). A small built-in table — no ICU dependency. The
/// browser delegates to the same table (wasm `format_number_locale`), so a
/// KPI, a table cell and an axis label read the same in the browser and in
/// the CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Locale {
    /// The BCP-47 tag (`de-DE`).
    pub tag: &'static str,
    /// Decimal mark.
    pub decimal: char,
    /// Thousands separator (may be a narrow no-break space).
    pub group: &'static str,
    /// Group thousands only from `3 + min_grouping` integer digits (CLDR's
    /// minimum grouping digits): `1` groups `1.234`, `2` (es-ES, it-IT,
    /// pl-PL, pt-PT) leaves `1234` and groups from `12.345`.
    pub min_grouping: u8,
    /// Currency symbol for `::MONEY`.
    pub currency: &'static str,
    /// Its ISO 4217 code (`USD`); a `::CURRENCY_CODE` or a `-u-cu-eur` tag
    /// extension replaces both (see [`Locale::with_currency_code`]).
    pub currency_code: &'static str,
    /// `1.234 €` (true) vs `€1,234` (false).
    pub currency_suffix: bool,
    /// `12,5 %` (true) vs `12.5%` (false).
    pub percent_space: bool,
    /// Compact suffixes for 1e3, 1e6, 1e9, 1e12 (`""` = no compact unit at
    /// that magnitude, the number is printed grouped instead).
    pub compact: [&'static str; 4],
    /// Short month names.
    pub months: [&'static str; 12],
    /// Date pattern: `Y`, `M`, `D` placeholders (`D.M.Y`, `M/D/Y`, …).
    pub date: &'static str,
    /// A panel's `::MONEY_SCALE` (#1430): `::MONEY` amounts in thousands /
    /// millions (`268 T€`); `None`: as always (compact from 10⁶). Carried in
    /// the tag as a private-use extension, `de-DE-x-sc-k`.
    pub amount_scale: Option<ScaleSpec>,
}

/// The space between amount and unit (`1.234 €`, `12,5 %`, `1,2 Mio.`) —
/// a plain space, as ggplot-rs's locale presets use on axes.
pub(crate) const UNIT_SPACE: &str = " ";

impl Locale {
    /// US English — the default (unchanged output of earlier releases).
    pub const EN_US: Locale = Locale {
        tag: "en-US",
        decimal: '.',
        group: ",",
        min_grouping: 1,
        currency: "$",
        currency_code: "USD",
        currency_suffix: false,
        percent_space: false,
        compact: ["K", "M", "B", "T"],
        months: [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ],
        date: "M/D/Y",
        amount_scale: None,
    };
    /// British English (`£`, day-first dates).
    pub const EN_GB: Locale = Locale {
        tag: "en-GB",
        currency: "£",
        currency_code: "GBP",
        date: "D/M/Y",
        amount_scale: None,
        ..Locale::EN_US
    };
    /// Irish English — English text with the euro (`€12,400`, `12.5%`,
    /// day-first dates): an English dashboard of a euro-area business (#276).
    pub const EN_IE: Locale = Locale {
        tag: "en-IE",
        currency: "€",
        currency_code: "EUR",
        date: "D/M/Y",
        amount_scale: None,
        ..Locale::EN_US
    };
    /// German (Germany): `1.234.567,5`, `1.234 €`, `12,5 %`, `1,2 Mio.`.
    pub const DE_DE: Locale = Locale {
        tag: "de-DE",
        decimal: ',',
        group: ".",
        min_grouping: 1,
        currency: "€",
        currency_code: "EUR",
        currency_suffix: true,
        percent_space: true,
        compact: ["", "Mio.", "Mrd.", "Bio."],
        months: [
            "Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.",
            "Dez.",
        ],
        date: "D.M.Y",
        amount_scale: None,
    };
    /// French (France): `1 234 567,5`, `1 234 €`, `12,5 %`.
    pub const FR_FR: Locale = Locale {
        tag: "fr-FR",
        decimal: ',',
        group: " ",
        min_grouping: 1,
        currency: "€",
        currency_code: "EUR",
        currency_suffix: true,
        percent_space: true,
        compact: ["k", "M", "Md", "Bn"],
        months: [
            "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.",
            "nov.", "déc.",
        ],
        date: "D/M/Y",
        amount_scale: None,
    };

    /// CLDR presets beyond the hand-written five (#1358): marks, minimum
    /// grouping, currency placement, compact units, month names and the
    /// date order as ICU formats them (generated from Node's `Intl`). A
    /// (narrow) no-break-space group mark is a plain space, as in [`FR_FR`](Self::FR_FR).
    #[rustfmt::skip]
    pub const PRESETS: &'static [Locale] = &[
        Locale {
            tag: "de-AT", decimal: ',', group: " ", min_grouping: 1,
            currency: "€", currency_code: "EUR", currency_suffix: false, percent_space: true,
            compact: ["", "Mio.", "Mrd.", "Bio."],
            months: ["Jän.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sep.", "Okt.", "Nov.", "Dez."],
            date: "D.M.Y",
            amount_scale: None,
        },
        Locale {
            tag: "de-CH", decimal: '.', group: "'", min_grouping: 1,
            currency: "CHF", currency_code: "CHF", currency_suffix: false, percent_space: false,
            compact: ["", "Mio.", "Mrd.", "Bio."],
            months: ["Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.", "Dez."],
            date: "D.M.Y",
            amount_scale: None,
        },
        Locale {
            tag: "fr-BE", decimal: ',', group: " ", min_grouping: 1,
            currency: "€", currency_code: "EUR", currency_suffix: true, percent_space: true,
            compact: ["k", "M", "Md", "Bn"],
            months: ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."],
            date: "D/M/Y",
            amount_scale: None,
        },
        Locale {
            tag: "fr-CH", decimal: ',', group: " ", min_grouping: 1,
            currency: "CHF", currency_code: "CHF", currency_suffix: true, percent_space: false,
            compact: ["k", "M", "Md", "Bn"],
            months: ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."],
            date: "D.M.Y",
            amount_scale: None,
        },
        Locale {
            tag: "fr-CA", decimal: ',', group: " ", min_grouping: 1,
            currency: "$", currency_code: "CAD", currency_suffix: true, percent_space: true,
            compact: ["k", "M", "G", "T"],
            months: ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juill.", "août", "sept.", "oct.", "nov.", "déc."],
            date: "Y-M-D",
            amount_scale: None,
        },
        Locale {
            tag: "it-IT", decimal: ',', group: ".", min_grouping: 2,
            currency: "€", currency_code: "EUR", currency_suffix: true, percent_space: false,
            compact: ["K", "Mln", "Mld", "Bln"],
            months: ["gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic"],
            date: "D/M/Y",
            amount_scale: None,
        },
        Locale {
            tag: "it-CH", decimal: '.', group: "'", min_grouping: 2,
            currency: "CHF", currency_code: "CHF", currency_suffix: false, percent_space: false,
            compact: ["K", "Mln", "Mld", "Bln"],
            months: ["gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic"],
            date: "D/M/Y",
            amount_scale: None,
        },
        Locale {
            tag: "es-ES", decimal: ',', group: ".", min_grouping: 2,
            currency: "€", currency_code: "EUR", currency_suffix: true, percent_space: true,
            compact: ["mil", "M", "", "B"],
            months: ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"],
            date: "D/M/Y",
            amount_scale: None,
        },
        Locale {
            tag: "es-MX", decimal: '.', group: ",", min_grouping: 1,
            currency: "$", currency_code: "MXN", currency_suffix: false, percent_space: false,
            compact: ["k", "M", "", "B"],
            months: ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic"],
            date: "D/M/Y",
            amount_scale: None,
        },
        Locale {
            tag: "nl-NL", decimal: ',', group: ".", min_grouping: 1,
            currency: "€", currency_code: "EUR", currency_suffix: false, percent_space: false,
            compact: ["K", "mln.", "mld.", "bln."],
            months: ["jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec"],
            date: "D-M-Y",
            amount_scale: None,
        },
        Locale {
            tag: "nl-BE", decimal: ',', group: ".", min_grouping: 1,
            currency: "€", currency_code: "EUR", currency_suffix: false, percent_space: false,
            compact: ["K", "mln.", "mld.", "bln."],
            months: ["jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec"],
            date: "D/M/Y",
            amount_scale: None,
        },
        Locale {
            tag: "pt-PT", decimal: ',', group: " ", min_grouping: 2,
            currency: "€", currency_code: "EUR", currency_suffix: true, percent_space: false,
            compact: ["mil", "M", "mM", "Bi"],
            months: ["jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.", "dez."],
            date: "D/M/Y",
            amount_scale: None,
        },
        Locale {
            tag: "pt-BR", decimal: ',', group: ".", min_grouping: 1,
            currency: "R$", currency_code: "BRL", currency_suffix: false, percent_space: false,
            compact: ["mil", "mi", "bi", "tri"],
            months: ["jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.", "dez."],
            date: "D/M/Y",
            amount_scale: None,
        },
        Locale {
            tag: "pl-PL", decimal: ',', group: " ", min_grouping: 2,
            currency: "zł", currency_code: "PLN", currency_suffix: true, percent_space: false,
            compact: ["tys.", "mln", "mld", "bln"],
            months: ["sty", "lut", "mar", "kwi", "maj", "cze", "lip", "sie", "wrz", "paź", "lis", "gru"],
            date: "D.M.Y",
            amount_scale: None,
        },
        Locale {
            tag: "sv-SE", decimal: ',', group: " ", min_grouping: 1,
            currency: "kr", currency_code: "SEK", currency_suffix: true, percent_space: true,
            compact: ["tn", "mn", "md", "bn"],
            months: ["jan.", "feb.", "mars", "apr.", "maj", "juni", "juli", "aug.", "sep.", "okt.", "nov.", "dec."],
            date: "Y-M-D",
            amount_scale: None,
        },
        Locale {
            tag: "da-DK", decimal: ',', group: ".", min_grouping: 1,
            currency: "kr.", currency_code: "DKK", currency_suffix: true, percent_space: true,
            compact: ["t", "mio.", "mia.", "bio."],
            months: ["jan.", "feb.", "mar.", "apr.", "maj", "jun.", "jul.", "aug.", "sep.", "okt.", "nov.", "dec."],
            date: "D.M.Y",
            amount_scale: None,
        },
        Locale {
            tag: "nb-NO", decimal: ',', group: " ", min_grouping: 1,
            currency: "kr", currency_code: "NOK", currency_suffix: true, percent_space: true,
            compact: ["k", "mill.", "mrd.", "bill."],
            months: ["jan.", "feb.", "mars", "apr.", "mai", "juni", "juli", "aug.", "sep.", "okt.", "nov.", "des."],
            date: "D.M.Y",
            amount_scale: None,
        },
        Locale {
            tag: "fi-FI", decimal: ',', group: " ", min_grouping: 1,
            currency: "€", currency_code: "EUR", currency_suffix: true, percent_space: true,
            compact: ["t.", "milj.", "mrd.", "bilj."],
            months: ["tammi", "helmi", "maalis", "huhti", "touko", "kesä", "heinä", "elo", "syys", "loka", "marras", "joulu"],
            date: "D.M.Y",
            amount_scale: None,
        },
        Locale {
            tag: "cs-CZ", decimal: ',', group: " ", min_grouping: 1,
            currency: "Kč", currency_code: "CZK", currency_suffix: true, percent_space: true,
            compact: ["tis.", "mil.", "mld.", "bil."],
            months: ["led", "úno", "bře", "dub", "kvě", "čvn", "čvc", "srp", "zář", "říj", "lis", "pro"],
            date: "D. M. Y",
            amount_scale: None,
        },
    ];

    /// Every supported tag: the hand-written five, then [`PRESETS`](Self::PRESETS).
    pub const TAGS: &'static [&'static str] = &[
        "en-US", "en-GB", "en-IE", "de-DE", "fr-FR", "de-AT", "de-CH", "fr-BE", "fr-CH", "fr-CA",
        "it-IT", "it-CH", "es-ES", "es-MX", "nl-NL", "nl-BE", "pt-PT", "pt-BR", "pl-PL", "sv-SE",
        "da-DK", "nb-NO", "fi-FI", "cs-CZ",
    ];

    /// Look up a BCP-47 tag (case-insensitive; `_` accepted): a preset for
    /// the exact tag ([`TAGS`](Self::TAGS)), else the language's main locale
    /// (`de`, `de-LU` → de-DE, `fr-LU` → fr-FR, `it` → it-IT, `pt` → pt-BR,
    /// `en` → en-US). English with a euro-area region
    /// (`en-DE`, `en-NL`, `en-EU` → en-IE (English with the euro)). `None`
    /// for an unknown language.
    pub fn from_tag(tag: &str) -> Option<Locale> {
        let t = tag.trim().replace('_', "-").to_ascii_lowercase();
        // `de-DE-x-sc-k`: a panel's ::MONEY_SCALE (#1430), private use
        if let Some((base, sc)) = t.split_once("-x-sc-") {
            let l = Locale::from_tag(base)?;
            return Some(Locale {
                amount_scale: ScaleSpec::parse(sc),
                ..l
            });
        }
        // `en-US-u-cu-eur`: the BCP-47 currency extension (#1064) — the
        // language's marks, another currency.
        if let Some((base, ext)) = t.split_once("-u-") {
            let l = Locale::from_tag(base)?;
            let mut keys = ext.split('-');
            while let Some(k) = keys.next() {
                if k == "cu" {
                    return Some(
                        keys.next()
                            .and_then(|c| l.with_currency_code(c))
                            .unwrap_or(l),
                    );
                }
            }
            return Some(l);
        }
        let exact = match t.as_str() {
            "en-us" => Some(Locale::EN_US),
            "en-gb" => Some(Locale::EN_GB),
            "en-ie" => Some(Locale::EN_IE),
            "de-de" => Some(Locale::DE_DE),
            "fr-fr" => Some(Locale::FR_FR),
            _ => Locale::PRESETS
                .iter()
                .find(|l| l.tag.eq_ignore_ascii_case(&t))
                .copied(),
        };
        exact.or_else(|| {
            // English with a euro-area region (or `en-EU`) is English with the euro.
            const EURO: &[&str] = &[
                "at", "be", "bg", "cy", "de", "ee", "es", "eu", "fi", "fr", "gr", "hr", "ie", "it",
                "lt", "lu", "lv", "mt", "nl", "pt", "si", "sk",
            ];
            let mut parts = t.split('-');
            if parts.next() == Some("en") {
                if let Some(r) = parts.find(|p| p.len() != 4) {
                    if EURO.contains(&r) {
                        return Some(Locale::EN_IE);
                    }
                }
            }
            // the language's main locale (CLDR's default region)
            let main = match t.split('-').next().unwrap_or("") {
                "en" => return Some(Locale::EN_US),
                "de" => return Some(Locale::DE_DE),
                "fr" => return Some(Locale::FR_FR),
                "it" => "it-IT",
                "es" => "es-ES",
                "nl" => "nl-NL",
                "pt" => "pt-BR",
                "pl" => "pl-PL",
                "sv" => "sv-SE",
                "da" => "da-DK",
                "nb" | "no" | "nn" => "nb-NO",
                "fi" => "fi-FI",
                "cs" => "cs-CZ",
                _ => return None,
            };
            Locale::PRESETS.iter().find(|l| l.tag == main).copied()
        })
    }

    /// The matching ggplot-rs locale (chart axes, legends, date labels).
    pub fn gg(&self) -> ggplot_rs::locale::Locale {
        let mut g = if self.tag == "en-IE" {
            let mut g = ggplot_rs::locale::Locale::en_gb();
            g.tag = "en-IE".into();
            g
        } else {
            ggplot_rs::locale::Locale::from_tag(self.tag)
        };
        if g.currency_symbol != self.currency {
            g = g.with_currency(self.currency);
        }
        if word_symbol(self.currency) {
            g.currency_spacing = UNIT_SPACE.into();
        }
        g
    }

    /// This locale with another currency (`'EUR'::CURRENCY_CODE`, #1064):
    /// its symbol, placed the locale's way (`€1,234` in en-US, `1.234 $` in
    /// de-DE). `None` for a code [`currency_symbol`] doesn't know.
    pub fn with_currency_code(self, code: &str) -> Option<Locale> {
        let (code, currency) = currency_symbol(code)?;
        Some(Locale {
            currency,
            currency_code: code,
            ..self
        })
    }

    /// The BCP-47 tag that [`from_tag`](Self::from_tag) reads back to this
    /// locale: the base tag, plus `-u-cu-eur` when the currency isn't the
    /// base's own.
    pub fn full_tag(&self) -> String {
        let base = self.full_tag_unscaled();
        match self.amount_scale {
            Some(ScaleSpec::Auto) => format!("{base}-x-sc-auto"),
            Some(ScaleSpec::Fixed(a)) => format!(
                "{base}-x-sc-{}",
                match a {
                    AmountScale::Full => "full",
                    AmountScale::K => "k",
                    AmountScale::M => "m",
                    AmountScale::B => "b",
                }
            ),
            None => base,
        }
    }

    /// This locale without a `::MONEY_SCALE` (a table scales its columns itself).
    pub fn unscaled(&self) -> Locale {
        Locale {
            amount_scale: None,
            ..*self
        }
    }

    fn full_tag_unscaled(&self) -> String {
        match Locale::from_tag(self.tag) {
            Some(b) if b.currency_code != self.currency_code => {
                format!(
                    "{}-u-cu-{}",
                    self.tag,
                    self.currency_code.to_ascii_lowercase()
                )
            }
            _ => self.tag.to_string(),
        }
    }

    /// `symbol amount` / `amount symbol` per the locale, with a space after a
    /// prefix word (`CHF 1,234`) but not a sign (`$1,234`).
    pub(crate) fn place_currency(&self, sign: &str, body: &str, sym: &str) -> String {
        if self.currency_suffix {
            format!("{sign}{body}{UNIT_SPACE}{sym}")
        } else if word_symbol(sym) {
            format!("{sign}{sym}{UNIT_SPACE}{body}")
        } else {
            format!("{sign}{sym}{body}")
        }
    }

    /// Is this the default (en-US) locale?
    pub fn is_default(&self) -> bool {
        *self == Locale::EN_US
    }

    /// Re-punctuate an en-US formatted number (`1,234.5`) for this locale.
    /// Non-numeric text passes through unchanged.
    pub fn localize(&self, en: &str) -> String {
        if self.is_default() {
            return en.to_string();
        }
        let mut out = String::with_capacity(en.len() + 4);
        let chars: Vec<char> = en.chars().collect();
        // the integer digits of the number a grouping comma at `i` sits in
        let int_digits = |i: usize| {
            let start = chars[..i]
                .iter()
                .rposition(|c| !(c.is_ascii_digit() || *c == ','))
                .map_or(0, |p| p + 1);
            chars[start..]
                .iter()
                .take_while(|c| c.is_ascii_digit() || **c == ',')
                .filter(|c| c.is_ascii_digit())
                .count()
        };
        for (i, &c) in chars.iter().enumerate() {
            let digit_before = i > 0 && chars[i - 1].is_ascii_digit();
            let digit_after = chars.get(i + 1).is_some_and(|d| d.is_ascii_digit());
            match c {
                // CLDR minimum grouping: `1234` stays whole under 2
                ',' if digit_before
                    && digit_after
                    && int_digits(i) < 3 + self.min_grouping as usize => {}
                ',' if digit_before && digit_after => out.push_str(self.group),
                '.' if digit_after => out.push(self.decimal),
                c => out.push(c),
            }
        }
        out
    }

    /// Format an ISO date (`2026-10-15`, optionally with a time part) per
    /// the locale's date pattern. Anything else passes through unchanged.
    pub fn format_date(&self, iso: &str) -> String {
        let s = iso.trim();
        let b = s.as_bytes();
        let iso_like = b.len() >= 10
            && b[4] == b'-'
            && b[7] == b'-'
            && b[..4].iter().all(u8::is_ascii_digit)
            && b[5..7].iter().all(u8::is_ascii_digit)
            && b[8..10].iter().all(u8::is_ascii_digit)
            && (b.len() == 10 || b[10] == b' ' || b[10] == b'T');
        if !iso_like {
            return iso.to_string();
        }
        let (y, m, d) = (&s[0..4], &s[5..7], &s[8..10]);
        let date = self.date.replace('Y', y).replace('M', m).replace('D', d);
        let rest = &s[10..];
        let time = rest.trim_start_matches(['T', ' ']);
        // Only a time may follow the date (`14:30`, `14:30:00.123+01`); text
        // that merely starts with a date (`2026-10-15 Ärger …`) is not one.
        let t = time.as_bytes();
        let is_time = t.len() >= 5
            && t[..2].iter().all(u8::is_ascii_digit)
            && t[2] == b':'
            && t[3..5].iter().all(u8::is_ascii_digit);
        if !time.is_empty() && !is_time {
            return iso.to_string();
        }
        if time.is_empty() || time.trim_start_matches("00:00:00").is_empty() {
            date
        } else {
            // `HH:MM:SS`; the text after it may be anything (non-ASCII
            // too), so cut on a char boundary.
            let end = time.char_indices().nth(8).map_or(time.len(), |(i, _)| i);
            format!("{date} {}", &time[..end])
        }
    }
}

/// ISO 4217 codes `::CURRENCY_CODE` and `::YFORMAT` know, with the symbol
/// an English reader expects (CLDR's, where it is unambiguous; the code
/// itself otherwise — `CHF 1,234`, `SEK 1,234`).
const CURRENCIES: &[(&str, &str)] = &[
    ("USD", "$"),
    ("EUR", "€"),
    ("GBP", "£"),
    ("JPY", "¥"),
    ("CNY", "CN¥"),
    ("INR", "₹"),
    ("KRW", "₩"),
    ("CHF", "CHF"),
    ("CAD", "CA$"),
    ("AUD", "A$"),
    ("NZD", "NZ$"),
    ("HKD", "HK$"),
    ("SGD", "SGD"),
    ("MXN", "MX$"),
    ("BRL", "R$"),
    ("SEK", "SEK"),
    ("NOK", "NOK"),
    ("DKK", "DKK"),
    ("ISK", "ISK"),
    ("PLN", "PLN"),
    ("CZK", "CZK"),
    ("HUF", "HUF"),
    ("RON", "RON"),
    ("BGN", "BGN"),
    ("TRY", "TRY"),
    ("ILS", "₪"),
    ("ZAR", "ZAR"),
    ("AED", "AED"),
    ("SAR", "SAR"),
    ("THB", "THB"),
    ("TWD", "NT$"),
    ("VND", "₫"),
    ("PHP", "₱"),
    ("IDR", "IDR"),
    ("MYR", "MYR"),
    ("UAH", "UAH"),
    ("RUB", "RUB"),
    ("ARS", "ARS"),
    ("CLP", "CLP"),
    ("COP", "COP"),
    ("EGP", "EGP"),
    ("NGN", "NGN"),
    ("KES", "KES"),
    ("PKR", "PKR"),
    ("BTC", "BTC"),
];

/// The known ISO 4217 code (`eur`, `EUR` → `("EUR", "€")`).
pub fn currency_symbol(code: &str) -> Option<(&'static str, &'static str)> {
    let c = code.trim();
    CURRENCIES
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(c))
        .copied()
}

/// Every code [`currency_symbol`] knows (for lint messages and the reference).
pub fn currency_codes() -> impl Iterator<Item = &'static str> {
    CURRENCIES.iter().map(|(k, _)| *k)
}

/// A symbol that is a word (`CHF`, `SEK`) — set off by a space as a prefix.
fn word_symbol(sym: &str) -> bool {
    sym.chars().last().is_some_and(|c| c.is_alphabetic())
}

impl Default for Locale {
    fn default() -> Self {
        Locale::EN_US
    }
}

/// Whether `c` is a valid XML 1.0 character. XML forbids every C0 control
/// character except tab/`\n`/`\r`, and (within the BMP) the two permanently
/// non-characters `U+FFFE`/`U+FFFF`; a lone surrogate can't be represented
/// in a Rust `char` at all, since `str`/`char` are always valid Unicode
/// scalar values. A raw invalid char written into SVG/XML text makes the
/// whole document fail to parse, so every escaper drops/replaces it.
fn is_xml_valid_char(c: char) -> bool {
    matches!(c,
        '\t' | '\n' | '\r'
        | '\u{20}'..='\u{D7FF}'
        | '\u{E000}'..='\u{FFFD}'
        | '\u{10000}'..='\u{10FFFF}'
    )
}

/// [`escape_xml`]'s five entities back to their characters.
pub fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// Escape text for HTML/XML **text and attribute** contexts: `& < > " '`,
/// and replace any character XML 1.0 disallows (stray control characters
/// below `0x20`, `U+FFFE`, `U+FFFF`) with `U+FFFD` so the result is always
/// well-formed XML. Use this for every user-controlled string written into
/// SVG/HTML — it is the one shared escaper every writer in the crate calls
/// (directly, or via [`crate::host::serving::html_escape`]).
pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if !is_xml_valid_char(c) => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
    out
}

/// Escape text for an HTML **attribute value** so it round-trips through a
/// browser's parser exactly (#340 finding A) — unlike [`escape_xml`], which
/// replaces an XML-invalid control character with U+FFFD (safe, but lossy:
/// the browser can no longer submit the original value back). Here such a
/// character is written as a numeric character reference (`&#1;`), which an
/// HTML5 parser (unlike strict XML) decodes back to the exact original code
/// point. Everything else is escaped the same way as [`escape_xml`].
///
/// Three inputs still can't round-trip (sec-review-342 I2), and all three
/// fail closed — the allow-list check simply rejects the resubmitted value,
/// as before this escaper existed:
/// - **U+0000 (NUL).** HTML5's own numeric-character-reference algorithm
///   defines `&#0;` as U+FFFD, so no attribute encoding can carry it — the
///   same pre-existing limitation a literal NUL already has in every HTML
///   parser (and in [`escape_xml`]).
/// - **CR and LF.** The browser's HTML parser itself normalizes a raw `\r`
///   (and `\r\n`) in an attribute value to `\n` during input preprocessing,
///   before this escaper's numeric reference would even apply; a `&#13;`
///   reference survives that step, but `application/x-www-form-urlencoded`
///   submission then normalizes every lone `\n` or `\r` it carries to
///   `\r\n`. Either way, an allowed value containing a bare CR or LF comes
///   back changed.
///
/// Use this only for an attribute a browser's own form submission reads
/// back (a served `<option value="…">`); for everything else — including
/// element text, where an entity reference decodes the same way but a stray
/// control character has no submission to round-trip — [`escape_xml`]
/// stays the right, non-surprising choice.
pub fn escape_xml_attr_roundtrip(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if !is_xml_valid_char(c) => out.push_str(&format!("&#{};", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Round half away from zero to `digits` decimals (matches `Intl.NumberFormat`
/// rounding for the values dashboards show), then print without trailing zeros
/// and with `,` thousands grouping.
fn grouped(n: f64, digits: u32) -> String {
    let p = 10f64.powi(digits as i32);
    let r = (n.abs() * p).round() / p;
    let neg = n < 0.0 && r != 0.0;
    let mut s = format!("{r:.*}", digits as usize);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    let (int, frac) = match s.find('.') {
        Some(i) => (s[..i].to_string(), s[i..].to_string()),
        None => (s.clone(), String::new()),
    };
    let mut g = String::with_capacity(int.len() + int.len() / 3);
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            g.push(',');
        }
        g.push(ch);
    }
    format!("{}{g}{frac}", if neg { "-" } else { "" })
}

/// Compact notation (`1.2K`, `53.8M`, `1.5B`, `2T`) with ≤ 1 decimal, like
/// `Intl.NumberFormat("en-US", {notation: "compact", maximumFractionDigits: 1})`.
fn compact(n: f64) -> String {
    compact_l(n, &Locale::EN_US)
}

/// [`compact`] with the locale's units (en-US punctuation; the caller
/// re-punctuates). A locale without a thousands unit (de-DE) prints values
/// below a million grouped.
fn compact_l(n: f64, l: &Locale) -> String {
    let mags = [1e3, 1e6, 1e9, 1e12];
    let round1 = |v: f64| (v * 10.0).round() / 10.0;
    let a = n.abs();
    let first = l.compact.iter().position(|u| !u.is_empty()).unwrap_or(0);
    if round1(a) < mags[first] {
        return grouped(n, if first == 0 { 1 } else { 0 });
    }
    // English locales (en-US, en-GB, en-IE) write the compact unit right
    // against the number (`53.8M`); every other locale puts a space before
    // it (`53,8 Mio.`, `1,2 M`, de-CH `1.2 Mio.`), as Intl does.
    let sep = if l.tag.starts_with("en") {
        ""
    } else {
        UNIT_SPACE
    };
    let units: Vec<(f64, String)> = mags
        .iter()
        .zip(l.compact.iter())
        .filter(|(_, u)| !u.is_empty())
        .map(|(m, u)| (*m, format!("{sep}{u}")))
        .collect();
    #[allow(non_snake_case)]
    let UNITS: Vec<(f64, &str)> = units.iter().map(|(m, u)| (*m, u.as_str())).collect();
    let sign = if n < 0.0 { "-" } else { "" };
    let mut k = UNITS
        .iter()
        .rposition(|(s, _)| round1(a) >= *s)
        .unwrap_or(0);
    let mut scaled = round1(a / UNITS[k].0);
    // Re-pick the unit after rounding, so 999_950 → "1M" (not "1000K"),
    // only into the next magnitude: a locale without a unit there (es-ES
    // has none for 1e9) stays at its last one, `2500 M`, as Intl does.
    if scaled >= 1e3 && k + 1 < UNITS.len() && UNITS[k + 1].0 == UNITS[k].0 * 1e3 {
        k += 1;
        scaled = round1(a / UNITS[k].0);
    }
    format!("{sign}{}{}", grouped(scaled, 1), UNITS[k].1)
}

/// [`format_number`] for a dashboard locale (`::LOCALE`). en-US is exactly
/// [`format_number`].
///
/// | fmt | en-US | de-DE | fr-FR |
/// |-----|-------|-------|-------|
/// | `Plain` | `1,234,567.5` | `1.234.567,5` | `1 234 567,5` |
/// | `Money` | `$12,400` | `12.400 €` | `12 400 €` |
/// | `Percent` | `12.5%` | `12,5 %` | `12,5 %` |
/// | `Compact` | `1.2M` | `1,2 Mio.` | `1,2 M` |
pub fn format_number_l(n: f64, fmt: MetricFmt, l: &Locale) -> String {
    if l.is_default() {
        return format_number(n, fmt);
    }
    if !n.is_finite() {
        return "–".into();
    }
    match fmt {
        MetricFmt::Plain => l.localize(&grouped(n, 2)),
        MetricFmt::Percent => {
            let sp = if l.percent_space { UNIT_SPACE } else { "" };
            format!("{}{sp}%", l.localize(&grouped(n, 1)))
        }
        MetricFmt::Compact => l.localize(&compact_l(n, l)),
        MetricFmt::Money if l.amount_scale.is_some() => {
            let sc = l.amount_scale.unwrap_or(ScaleSpec::Auto);
            format_amount(n, sc.pick(n.abs()), l, l.currency)
        }
        MetricFmt::Money => {
            let body = if n.abs() >= 1e6 {
                compact_l(n.abs(), l)
            } else {
                grouped(n.abs(), 0)
            };
            let neg = n < 0.0 && body.chars().any(|c| c.is_ascii_digit() && c != '0');
            let body = l.localize(&body);
            let sign = if neg { "-" } else { "" };
            l.place_currency(sign, &body, l.currency)
        }
    }
}

/// Format a KPI / table number the way the dashboard shows it (en-US, pinned so
/// every viewer sees the same text). Non-finite → `–`.
///
/// | fmt | rule | examples |
/// |-----|------|----------|
/// | `Plain` (`::METRIC`) | grouped, ≤ 2 decimals | `1,234.57`, `3` |
/// | `Money` | `$`, grouped, 0 decimals; compact ≥ 1e6 | `$12,400`, `$53.8M`, `-$1,200` |
/// | `Percent` | grouped, ≤ 1 decimal, `%` (value is already ×100) | `46%`, `12.3%` |
/// | `Compact` | K/M/B/T, ≤ 1 decimal | `1.2K`, `12K`, `1.5M` |
pub fn format_number(n: f64, fmt: MetricFmt) -> String {
    if !n.is_finite() {
        return "–".into();
    }
    match fmt {
        MetricFmt::Plain => grouped(n, 2),
        MetricFmt::Percent => format!("{}%", grouped(n, 1)),
        MetricFmt::Compact => compact(n),
        MetricFmt::Money => {
            let body = if n.abs() >= 1e6 {
                compact(n.abs())
            } else {
                grouped(n.abs(), 0)
            };
            let neg = n < 0.0 && body.chars().any(|c| c.is_ascii_digit() && c != '0');
            format!("{}${body}", if neg { "-" } else { "" })
        }
    }
}

/// Parse a format token (`METRIC`, `MONEY`, `PERCENT`, `COMPACT`, or any of
/// their aliases) — used by the wasm `format_number` export.
pub fn metric_fmt_of(token: &str) -> MetricFmt {
    match crate::parse_role(token) {
        Some(crate::Role::Metric(f)) => f,
        _ => MetricFmt::Plain,
    }
}

/// `::MONEY_SCALE` (#1430): the unit an amount is shown in — full, thousands
/// (`268 T€`, `€268K`), millions (`61,6 Mio. €`) or billions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmountScale {
    Full,
    K,
    M,
    B,
}

/// A written scale: one unit, or `auto` (picked from the magnitude).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScaleSpec {
    Auto,
    Fixed(AmountScale),
}

impl ScaleSpec {
    /// `'auto'`, `'K'` (`T`, `Tsd`, `thousand`), `'M'` (`Mio`, `million`),
    /// `'B'` (`Mrd`, `Bn`, `billion`), `'full'` (`none`, `1`).
    pub fn parse(s: &str) -> Option<ScaleSpec> {
        let low = s.trim().trim_end_matches('.').to_lowercase();
        Some(match low.as_str() {
            "auto" => ScaleSpec::Auto,
            "k" | "t" | "tsd" | "thousand" | "thousands" | "t€" | "k€" | "€k" | "$k" => {
                ScaleSpec::Fixed(AmountScale::K)
            }
            "m" | "mio" | "mn" | "million" | "millions" | "€m" | "$m" => {
                ScaleSpec::Fixed(AmountScale::M)
            }
            "b" | "bn" | "mrd" | "md" | "billion" | "billions" | "€b" | "$b" => {
                ScaleSpec::Fixed(AmountScale::B)
            }
            "full" | "none" | "1" | "unit" | "units" => ScaleSpec::Fixed(AmountScale::Full),
            _ => return None,
        })
    }

    /// The unit for values up to `max_abs`: `auto` takes thousands from
    /// 10 000, millions from 10⁶, billions from 10⁹.
    pub fn pick(self, max_abs: f64) -> AmountScale {
        match self {
            ScaleSpec::Fixed(s) => s,
            ScaleSpec::Auto if max_abs >= 1e9 => AmountScale::B,
            ScaleSpec::Auto if max_abs >= 1e6 => AmountScale::M,
            ScaleSpec::Auto if max_abs >= 1e4 => AmountScale::K,
            ScaleSpec::Auto => AmountScale::Full,
        }
    }
}

impl AmountScale {
    pub fn divisor(self) -> f64 {
        match self {
            AmountScale::Full => 1.0,
            AmountScale::K => 1e3,
            AmountScale::M => 1e6,
            AmountScale::B => 1e9,
        }
    }
}

/// What goes before and after the number of an amount in `scale` and
/// currency `sym`, in the locale: German finance writes thousands as `T€`
/// (`268 T€`, `TCHF`), French `k€`, English `€268K`; millions and billions
/// take the locale's compact words (`61,6 Mio. €`, `€61.6M`).
pub fn amount_affixes(scale: AmountScale, l: &Locale, sym: &str) -> (String, String) {
    let english = l.tag.starts_with("en");
    let german = l.tag.starts_with("de");
    let word = match scale {
        AmountScale::Full => "",
        AmountScale::K if german => "T",
        AmountScale::K if l.tag.starts_with("fr") => "k",
        AmountScale::K => l.compact[0],
        AmountScale::M => l.compact[1],
        AmountScale::B => l.compact[2],
    };
    let word = if word.is_empty() && scale != AmountScale::Full {
        // no word at that step (es-ES has none for 10⁹): the English letter
        match scale {
            AmountScale::K => "K",
            AmountScale::M => "M",
            _ => "B",
        }
    } else {
        word
    };
    if scale == AmountScale::Full {
        return match l.place_currency("", "1", sym).split_once('1') {
            Some((a, b)) => (a.to_string(), b.to_string()),
            None => (String::new(), String::new()),
        };
    }
    if english {
        // €268K, $61.6M (a word symbol keeps its space: CHF 268K)
        let before = if word_symbol(sym) {
            format!("{sym}{UNIT_SPACE}")
        } else {
            sym.to_string()
        };
        (before, word.to_string())
    } else if german && scale == AmountScale::K {
        (String::new(), format!("{UNIT_SPACE}T{sym}"))
    } else if l.tag.starts_with("fr") && scale == AmountScale::K {
        (String::new(), format!("{UNIT_SPACE}k{sym}"))
    } else if l.currency_suffix || german {
        (
            String::new(),
            format!("{UNIT_SPACE}{word}{UNIT_SPACE}{sym}"),
        )
    } else {
        (format!("{sym}{UNIT_SPACE}"), format!("{UNIT_SPACE}{word}"))
    }
}

/// The unit of a scaled amount as a header names it: `T€`, `Mio. €`, `€K`.
pub fn amount_unit(scale: AmountScale, l: &Locale, sym: &str) -> String {
    let (a, b) = amount_affixes(scale, l, sym);
    format!("{}{}", a.trim(), b.trim())
}

/// An amount in `scale` (a KPI, an axis tick): ≤ 1 decimal below 100 units
/// of the scale, none above, a true minus sign (`−268 T€`, `€61.6M`); a full
/// amount reads as `::MONEY` does, with a true minus.
pub fn format_amount(n: f64, scale: AmountScale, l: &Locale, sym: &str) -> String {
    if !n.is_finite() {
        return "–".into();
    }
    let v = n.abs() / scale.divisor();
    let dec = if scale == AmountScale::Full || v >= 100.0 {
        0
    } else {
        1
    };
    let mut body = grouped(v, dec);
    if body.ends_with(".0") {
        body.truncate(body.len() - 2);
    }
    let neg = n < 0.0 && body.chars().any(|c| c.is_ascii_digit() && c != '0');
    let (a, b) = amount_affixes(scale, l, sym);
    format!(
        "{}{a}{}{b}",
        if neg { "\u{2212}" } else { "" },
        l.localize(&body)
    )
}

/// An axis tick in `scale`: as [`format_amount`], with up to two decimals
/// (trailing zeros dropped) so ticks 0.25 apart stay apart (`0,25 Mio. €`).
pub fn format_amount_tick(n: f64, scale: AmountScale, l: &Locale, sym: &str) -> String {
    if !n.is_finite() {
        return "–".into();
    }
    let v = n.abs() / scale.divisor();
    let mut body = grouped(v, if scale == AmountScale::Full { 0 } else { 2 });
    if body.contains('.') {
        body = body.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    let neg = n < 0.0 && body.chars().any(|c| c.is_ascii_digit() && c != '0');
    let (a, b) = amount_affixes(scale, l, sym);
    format!(
        "{}{a}{}{b}",
        if neg { "\u{2212}" } else { "" },
        l.localize(&body)
    )
}

/// The currency symbol a `::YFORMAT` spec names (`'€'`, `'eur'`, `'CHF'`), if any.
pub fn yformat_currency(spec: &str) -> Option<String> {
    match ValueFmt::parse(spec) {
        ValueFmt::Currency(sym) => Some(sym),
        _ => None,
    }
}

/// How a chart value reads: the panel's `::YFORMAT` spec (the same keywords
/// and prefix/suffix rule as the axis labels), plus the share kinds whose
/// values are fractions.
#[derive(Clone, Debug, PartialEq)]
pub enum ValueFmt {
    /// Grouped number.
    Plain,
    /// A currency symbol (placed per locale: `$1,200.50`, `1.200,50 €`).
    Currency(String),
    /// Already in percent units (`12.5` → `12.5%`).
    Percent,
    /// A fraction shown as percent (`0.125` → `12.5%`).
    Share,
    /// A literal prefix (`CHF 1,200`).
    Prefix(String),
    /// A literal suffix (`12 kg`).
    Suffix(String),
}

impl ValueFmt {
    /// Parse a `::YFORMAT` spec (`'$'`, `'€'`, `'percent'`, `'comma'`,
    /// `' kg'`, `'CHF '`, …); empty → plain.
    pub fn parse(spec: &str) -> ValueFmt {
        let s = spec.trim_end_matches(';');
        let low = s.trim().to_ascii_lowercase();
        match low.as_str() {
            "" | "," | "comma" | "thousands" | "number" => ValueFmt::Plain,
            "$" | "usd" | "dollar" | "dollars" => ValueFmt::Currency("$".into()),
            "€" | "eur" | "euro" | "euros" => ValueFmt::Currency("€".into()),
            "£" | "gbp" | "pound" | "pounds" => ValueFmt::Currency("£".into()),
            "¥" | "jpy" | "yen" | "cny" | "yuan" => ValueFmt::Currency("¥".into()),
            "%" | "percent" | "pct" => ValueFmt::Percent,
            c if currency_symbol(c).is_some() && c == s.to_ascii_lowercase() => {
                ValueFmt::Currency(currency_symbol(c).unwrap().1.into())
            }
            _ => match s.strip_prefix(' ') {
                Some(suffix) => ValueFmt::Suffix(suffix.trim().to_string()),
                None => ValueFmt::Prefix(s.to_string()),
            },
        }
    }

    /// The full value, as a tooltip shows it: grouped, ≤ 2 decimals, none
    /// from 10 000 on (a currency amount with cents keeps both digits:
    /// `$1,234.50`).
    pub fn full(&self, n: f64, l: &Locale) -> String {
        self.write(n, l, false)
    }

    /// The short value, as a label on a mark shows it: compact from 10 000
    /// on (`12K`, `1.2 Mio.`), fewer decimals as the number grows.
    pub fn short(&self, n: f64, l: &Locale) -> String {
        self.write(n, l, true)
    }

    fn write(&self, n: f64, l: &Locale, short: bool) -> String {
        if !n.is_finite() {
            return "–".into();
        }
        let v = if *self == ValueFmt::Share {
            n * 100.0
        } else {
            n
        };
        let a = v.abs();
        let body = if short && a >= 1e4 {
            compact_l(a, l)
        } else if short {
            grouped(
                a,
                if a >= 100.0 {
                    0
                } else if a >= 10.0 {
                    1
                } else {
                    2
                },
            )
        } else if a >= 1e4 {
            // #877: no cents or fractions on large values (`4,952,845`,
            // not `4,952,845.12`); the tooltip still shows every digit.
            grouped(a, 0)
        } else if matches!(self, ValueFmt::Currency(_)) {
            // An amount with cents keeps both digits: $12.50, not $12.5.
            let g = grouped(a, 2);
            match g.find('.') {
                Some(i) if g.len() - i == 2 => format!("{g}0"),
                _ => g,
            }
        } else if a > 0.0 && a < 0.1 {
            // #877: a small value keeps three significant digits (a density
            // of 0.000234 isn't "0"); trailing zeros still go.
            let lead = (-a.log10()).ceil() as u32;
            grouped(a, (lead + 2).clamp(2, 12))
        } else {
            grouped(a, 2)
        };
        self.finish(v, body, l)
    }

    /// The short form of every value of one series, in **one** style (data
    /// labels, #959): compact for all when the largest is ≥ 10 000 (`15.1K`,
    /// `9.8K`, not `15.1K` next to `9,800`), else one decimal count for all,
    /// from the largest (`12`, `8`, not `12` next to `8.25`).
    pub fn short_series(&self, vals: &[f64], l: &Locale) -> Vec<String> {
        let scale = |n: f64| {
            if *self == ValueFmt::Share {
                n * 100.0
            } else {
                n
            }
        };
        let max = vals
            .iter()
            .filter(|v| v.is_finite())
            .map(|v| scale(*v).abs())
            .fold(0.0, f64::max);
        let digits = if max >= 100.0 {
            0
        } else if max >= 10.0 {
            1
        } else {
            2
        };
        vals.iter()
            .map(|&n| {
                if !n.is_finite() {
                    return "–".into();
                }
                let v = scale(n);
                let body = if max >= 1e4 {
                    compact_l(v.abs(), l)
                } else {
                    grouped(v.abs(), digits)
                };
                self.finish(v, body, l)
            })
            .collect()
    }

    /// Sign, locale and the format's own affix around a formatted `body`.
    fn finish(&self, v: f64, body: String, l: &Locale) -> String {
        let neg = v < 0.0 && body.chars().any(|c| c.is_ascii_digit() && c != '0');
        let sign = if neg { "-" } else { "" };
        let body = l.localize(&body);
        let pct = if l.percent_space { " %" } else { "%" };
        match self {
            ValueFmt::Plain => format!("{sign}{body}"),
            ValueFmt::Percent | ValueFmt::Share => format!("{sign}{body}{pct}"),
            ValueFmt::Currency(sym) => l.place_currency(sign, &body, sym),
            ValueFmt::Prefix(sym) => format!("{sign}{sym}{body}"),
            ValueFmt::Suffix(unit) => format!("{sign}{body} {unit}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_series_is_labelled_in_one_style() {
        let us = Locale::EN_US;
        let f = |spec: &str, v: &[f64]| ValueFmt::parse(spec).short_series(v, &us);
        assert_eq!(
            f("", &[15100.0, 12400.0, 9800.0, 7300.0]),
            ["15.1K", "12.4K", "9.8K", "7.3K"]
        );
        assert_eq!(f("", &[12.0, -8.25, 15.0]), ["12", "-8.3", "15"]);
        assert_eq!(f("€", &[1_250_000.0, 830_000.0]), ["€1.3M", "€830K"]);
        assert_eq!(f("", &[0.5, 0.25]), ["0.5", "0.25"]);
        assert_eq!(f("", &[f64::NAN, 3.0]), ["–", "3"]);
    }

    #[test]
    fn value_formats() {
        let us = Locale::EN_US;
        let de = Locale::DE_DE;
        let f = |spec: &str, n: f64| ValueFmt::parse(spec).full(n, &us);
        assert_eq!(f("$", 1234.5), "$1,234.50");
        assert_eq!(f("$", 12.5), "$12.50");
        assert_eq!(f("usd", -12.0), "-$12");
        assert_eq!(f("€", 1_200_000.0), "€1,200,000");
        assert_eq!(f("percent", 12.345), "12.35%");
        assert_eq!(f(" kg", 1200.0), "1,200 kg");
        assert_eq!(f("CHF ", 3.0), "CHF 3");
        assert_eq!(f("", 121.94), "121.94");
        // #877: large values drop their decimals (pie/donut tooltips)
        assert_eq!(f("", 8_237_528.1), "8,237,528");
        assert_eq!(f("€", 4_952_845.12), "€4,952,845");
        assert_eq!(ValueFmt::parse("€").full(4_952_845.12, &de), "4.952.845 €");
        assert_eq!(f("", 9_999.5), "9,999.5");
        // #877: small values keep three significant digits, not "0"
        assert_eq!(f("", 0.000234), "0.000234");
        assert_eq!(f("", 0.0123), "0.0123");
        assert_eq!(f("", 0.05), "0.05");
        assert_eq!(f("", 0.5), "0.5");
        assert_eq!(f("", 0.0), "0");
        assert_eq!(ValueFmt::Share.full(0.125, &us), "12.5%");
        assert_eq!(ValueFmt::parse("€").full(1234.5, &de), "1.234,50 €");
        assert_eq!(ValueFmt::parse("€").full(12.5, &de), "12,50 €");
        assert_eq!(ValueFmt::Percent.full(12.5, &de), "12,5 %");
        let s = |spec: &str, n: f64| ValueFmt::parse(spec).short(n, &us);
        assert_eq!(s("$", 1_234_567.0), "$1.2M");
        assert_eq!(s("", 121.94), "122");
        assert_eq!(s("", 12.34), "12.3");
        assert_eq!(s("", 0.1234), "0.12");
        assert_eq!(s("", 9999.0), "9,999");
        assert_eq!(ValueFmt::Plain.short(15_000.0, &de), "15.000");
        assert_eq!(f("$", f64::NAN), "–");
    }

    /// Shared test vectors — `web/app.js` delegates `fmtNum` to the wasm
    /// export of [`format_number`], so these pin the browser output too.
    pub const VECTORS: &[(f64, MetricFmt, &str)] = &[
        (12400.0, MetricFmt::Money, "$12,400"),
        (-1200.4, MetricFmt::Money, "-$1,200"),
        (53_800_000.0, MetricFmt::Money, "$53.8M"),
        (2_500_000_000.0, MetricFmt::Money, "$2.5B"),
        (0.0, MetricFmt::Money, "$0"),
        (46.0, MetricFmt::Percent, "46%"),
        (12.345, MetricFmt::Percent, "12.3%"),
        (1234.56, MetricFmt::Percent, "1,234.6%"),
        (999.0, MetricFmt::Compact, "999"),
        (1234.0, MetricFmt::Compact, "1.2K"),
        (12000.0, MetricFmt::Compact, "12K"),
        (999_950.0, MetricFmt::Compact, "1M"),
        (1_500_000.0, MetricFmt::Compact, "1.5M"),
        (-2_000_000_000.0, MetricFmt::Compact, "-2B"),
        (3.0, MetricFmt::Plain, "3"),
        (1234.567, MetricFmt::Plain, "1,234.57"),
        (2.5, MetricFmt::Plain, "2.5"),
        (-1_000_000.0, MetricFmt::Plain, "-1,000,000"),
        (0.125, MetricFmt::Plain, "0.13"),
        (f64::NAN, MetricFmt::Plain, "–"),
        (f64::INFINITY, MetricFmt::Money, "–"),
    ];

    #[test]
    fn number_vectors() {
        for (n, f, want) in VECTORS {
            assert_eq!(format_number(*n, *f), *want, "{n} {f:?}");
        }
    }

    #[test]
    fn escape_is_attribute_safe() {
        assert_eq!(
            escape_xml(r#"<a href="x" onclick='y'>&</a>"#),
            "&lt;a href=&quot;x&quot; onclick=&#39;y&#39;&gt;&amp;&lt;/a&gt;"
        );
    }

    #[test]
    fn escape_xml_replaces_xml_invalid_control_characters() {
        // \t \n \r stay as-is: they're valid XML 1.0 characters.
        assert_eq!(escape_xml("a\tb\nc\rd"), "a\tb\nc\rd");
        // Every other C0 control character is XML-invalid and would make
        // the document fail to parse — replace it with U+FFFD.
        assert_eq!(
            escape_xml("a\u{0}b\u{1}c\u{1F}d\u{7F}"),
            "a\u{FFFD}b\u{FFFD}c\u{FFFD}d\u{7F}"
        );
        // U+FFFE / U+FFFF are permanent BMP non-characters, also invalid.
        assert_eq!(escape_xml("x\u{FFFE}y\u{FFFF}z"), "x\u{FFFD}y\u{FFFD}z");
        // Ordinary text (including astral chars) is untouched.
        assert_eq!(escape_xml("caf\u{e9} \u{1F600}"), "caf\u{e9} \u{1F600}");
    }

    #[test]
    fn escape_xml_attr_roundtrip_carries_control_characters_as_numeric_refs() {
        // #340 finding A: every XML-invalid character escape_xml would
        // replace with U+FFFD is instead a numeric character reference,
        // which an HTML5 attribute parser decodes back to the exact
        // original code point — except U+0000, which no HTML encoding can
        // carry (its own spec defines `&#0;` as U+FFFD too).
        assert_eq!(
            escape_xml_attr_roundtrip("a\u{1}b\u{1F}c\u{7F}"),
            "a&#1;b&#31;c\u{7F}"
        );
        assert_eq!(escape_xml_attr_roundtrip("a\u{0}b"), "a&#0;b");
        assert_eq!(
            escape_xml_attr_roundtrip("x\u{FFFE}y\u{FFFF}z"),
            "x&#65534;y&#65535;z"
        );
        // \t \n \r, and everything else escape_xml keeps or escapes the
        // same way (&, <, >, ", '), are identical between the two escapers.
        assert_eq!(
            escape_xml_attr_roundtrip("a\tb\nc\rd & <x> \"y\" 'z'"),
            escape_xml("a\tb\nc\rd & <x> \"y\" 'z'")
        );
    }

    #[test]
    fn a_currency_code_keeps_the_language_and_changes_the_currency() {
        // #1064: euros on an English dashboard, dollars on a German one
        let eur = Locale::EN_US.with_currency_code("eur").unwrap();
        assert_eq!(
            format_number_l(889_560.0, MetricFmt::Money, &eur),
            "€889,560"
        );
        let usd = Locale::DE_DE.with_currency_code("USD").unwrap();
        assert_eq!(format_number_l(1234.0, MetricFmt::Money, &usd), "1.234 $");
        // a word symbol is set off by a space before the amount
        let chf = Locale::EN_US.with_currency_code("CHF").unwrap();
        assert_eq!(
            format_number_l(-12_400.0, MetricFmt::Money, &chf),
            "-CHF 12,400"
        );
        assert_eq!(chf.gg().currency_affixes("CHF").0, "CHF ");
        assert_eq!(Locale::EN_US.with_currency_code("XYZ"), None);
        // the tag carries it (the browser hands panels' locales over as tags)
        assert_eq!(eur.full_tag(), "en-US-u-cu-eur");
        assert_eq!(Locale::from_tag("en-US-u-cu-eur"), Some(eur));
        assert_eq!(Locale::from_tag("de-u-cu-usd"), Some(usd));
        assert_eq!(Locale::from_tag("en-US-u-cu-xyz"), Some(Locale::EN_US));
        assert_eq!(Locale::from_tag("xx-u-cu-eur"), None);
        assert_eq!(Locale::DE_DE.full_tag(), "de-DE");
        assert_eq!(Locale::EN_US.with_currency_code("usd"), Some(Locale::EN_US));
        // ::YFORMAT takes an ISO code too
        assert_eq!(ValueFmt::parse("CHF"), ValueFmt::Currency("CHF".into()));
        assert_eq!(
            ValueFmt::parse("CHF ").full(1200.0, &Locale::EN_US),
            "CHF 1,200"
        );
        assert_eq!(
            ValueFmt::parse("CHF").full(1200.0, &Locale::DE_DE),
            "1.200 CHF"
        );
    }

    #[test]
    fn english_with_the_euro() {
        for tag in ["en-IE", "en-de", "en_NL", "en-EU"] {
            assert_eq!(Locale::from_tag(tag), Some(Locale::EN_IE), "{tag}");
        }
        assert_eq!(Locale::from_tag("en-CH"), Some(Locale::EN_US));
        assert_eq!(Locale::from_tag("en"), Some(Locale::EN_US));
        assert_eq!(Locale::from_tag("en-GB"), Some(Locale::EN_GB));
        assert_eq!(Locale::EN_IE.gg().currency_symbol, "€");
        assert_eq!(Locale::EN_IE.gg().tag, "en-IE");
    }
}

#[cfg(test)]
mod cldr_1358_tests {
    use super::*;

    /// #1358: a CLDR preset's axes (ggplot-rs) use the same marks as its
    /// KPIs and tables, and other tags fall back by language, then en-US.
    #[test]
    fn presets_axes_and_fallbacks() {
        let ch = Locale::from_tag("de-CH").unwrap();
        assert_eq!(ch.gg().big_mark, ch.group);
        assert_eq!(ch.gg().decimal_mark, ch.decimal.to_string());
        assert_eq!(ch.gg().tag, "de-CH");
        assert_eq!(Locale::from_tag("it").unwrap().tag, "it-IT");
        assert_eq!(Locale::from_tag("pt").unwrap().tag, "pt-BR");
        assert_eq!(Locale::from_tag("es-AR").unwrap().tag, "es-ES");
        assert_eq!(Locale::from_tag("de-LU").unwrap().tag, "de-DE");
        assert!(Locale::from_tag("xx-YY").is_none());
        for t in Locale::TAGS {
            assert_eq!(Locale::from_tag(t).unwrap().tag, *t);
        }
        // CLDR minimum grouping: es-ES leaves 4 digits whole
        let es = Locale::from_tag("es-ES").unwrap();
        assert_eq!(format_number_l(1234.5, MetricFmt::Plain, &es), "1234,5");
        assert_eq!(format_number_l(12345.0, MetricFmt::Plain, &es), "12.345");
    }

    #[test]
    fn a_locale_without_a_unit_stays_at_its_last_one() {
        // #1423: es-ES / es-MX have no unit for 1e9 — Intl gives `2500 M`
        let es = Locale::from_tag("es-ES").unwrap();
        assert_eq!(format_number_l(2.5e9, MetricFmt::Compact, &es), "2500 M");
        assert_eq!(
            format_number_l(999.0e9, MetricFmt::Compact, &es),
            "999.000 M"
        );
        assert_eq!(format_number_l(2.5e12, MetricFmt::Compact, &es), "2,5 B");
        let mx = Locale::from_tag("es-MX").unwrap();
        assert_eq!(format_number_l(2.5e9, MetricFmt::Compact, &mx), "2,500 M");
        // every locale: a value never prints as 0 in compact notation
        for t in Locale::TAGS {
            let l = Locale::from_tag(t).unwrap();
            for e in 3..=14 {
                let n = 2.5 * 10f64.powi(e);
                let out = format_number_l(n, MetricFmt::Compact, &l);
                assert!(
                    out.starts_with(|c: char| c.is_ascii_digit() && c != '0'),
                    "{t} {n}: {out}"
                );
            }
        }
    }

    #[test]
    fn only_english_writes_the_compact_unit_without_a_space() {
        // #1428: de-CH, it-CH, es-MX use a `.` decimal but are not English
        let f =
            |t: &str, n: f64| format_number_l(n, MetricFmt::Compact, &Locale::from_tag(t).unwrap());
        assert_eq!(f("de-CH", 1.2e6), "1.2 Mio.");
        assert_eq!(f("it-CH", 2.5e9), "2.5 Mld");
        assert_eq!(f("es-MX", 1.2e6), "1.2 M");
        assert_eq!(f("en-GB", 1.2e6), "1.2M");
    }

    /// #1430: amounts in thousands / millions, the locale's way.
    #[test]
    fn amount_scales() {
        let de = Locale::DE_DE;
        let en = Locale::from_tag("en-US-u-cu-eur").unwrap();
        let fr = Locale::FR_FR;
        let k = AmountScale::K;
        assert_eq!(format_amount(-268_365.0, k, &de, "€"), "\u{2212}268 T€");
        assert_eq!(format_amount(84_000.0, k, &de, "€"), "84 T€");
        assert_eq!(format_amount(12_500.0, k, &de, "€"), "12,5 T€");
        assert_eq!(
            format_amount(61_612_345.0, AmountScale::M, &de, "€"),
            "61,6 Mio. €"
        );
        assert_eq!(format_amount(-268_365.0, k, &en, "€"), "\u{2212}€268K");
        assert_eq!(
            format_amount(61_612_345.0, AmountScale::M, &en, "€"),
            "€61.6M"
        );
        assert_eq!(format_amount(268_000.0, k, &fr, "€"), "268 k€");
        assert_eq!(
            format_amount(268_000.0, k, &Locale::from_tag("de-CH").unwrap(), "CHF"),
            "268 TCHF"
        );
        assert_eq!(
            format_amount(-268_365.0, AmountScale::Full, &de, "€"),
            "\u{2212}268.365 €"
        );
        assert_eq!(amount_unit(k, &de, "€"), "T€");
        assert_eq!(amount_unit(AmountScale::M, &de, "€"), "Mio. €");
        assert_eq!(amount_unit(k, &en, "€"), "€K");
        // es-ES has no word for 10⁹: the English letter
        assert_eq!(
            format_amount(
                2.5e9,
                AmountScale::B,
                &Locale::from_tag("es-ES").unwrap(),
                "€"
            ),
            "2,5 B €"
        );
        // ticks keep two decimals
        assert_eq!(
            format_amount_tick(250_000.0, AmountScale::M, &de, "€"),
            "0,25 Mio. €"
        );
        assert_eq!(format_amount_tick(400_000.0, k, &de, "€"), "400 T€");
        // auto: K from 10 000, M from 10⁶
        let a = ScaleSpec::Auto;
        assert_eq!(
            (a.pick(9_999.0), a.pick(268_365.0), a.pick(6.2e7)),
            (AmountScale::Full, k, AmountScale::M)
        );
        assert_eq!(ScaleSpec::parse("Tsd."), Some(ScaleSpec::Fixed(k)));
        assert_eq!(ScaleSpec::parse("nope"), None);
        // the scale rides with the tag, ::MONEY formats in it
        let l = Locale::from_tag("de-DE-x-sc-auto").unwrap();
        assert_eq!(l.amount_scale, Some(ScaleSpec::Auto));
        assert_eq!(
            format_number_l(-268_365.0, MetricFmt::Money, &l),
            "\u{2212}268 T€"
        );
        assert_eq!(
            format_number_l(61_612_345.0, MetricFmt::Money, &l),
            "61,6 Mio. €"
        );
        assert_eq!(format_number_l(8_400.0, MetricFmt::Money, &l), "8.400 €");
        assert_eq!(Locale::from_tag(&l.full_tag()), Some(l));
        let l = Locale::from_tag("de-DE-u-cu-chf-x-sc-k").unwrap();
        assert_eq!(
            (l.currency_code, l.amount_scale),
            ("CHF", Some(ScaleSpec::Fixed(k)))
        );
        // without a scale: unchanged
        assert_eq!(
            format_number_l(-268_365.0, MetricFmt::Money, &de),
            "-268.365 €"
        );
    }

    #[test]
    fn text_that_starts_with_a_date_is_not_a_date() {
        // #1424: this used to panic (a byte slice inside `Ä`)
        let de = Locale::DE_DE;
        let note = "2026-10-15 Ärger über Lieferung";
        assert_eq!(de.format_date(note), note);
        assert_eq!(de.format_date("2026-10-15 14:30:00"), "15.10.2026 14:30:00");
        assert_eq!(
            de.format_date("2026-10-15T14:30:00.123ü"),
            "15.10.2026 14:30:00"
        );
        assert_eq!(de.format_date("2026-10-15"), "15.10.2026");
    }
}
