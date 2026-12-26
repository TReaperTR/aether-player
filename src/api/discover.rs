use anyhow::{anyhow, Result};
use chrono::{NaiveDate, Utc};
use futures::future::select_ok;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::stremio::{
    extract_imdb_id, metahub_background_url, metahub_poster_url, DiscoverSort, DiscoverYearRange,
    InstalledAddon, MetaSummary, StremioClient,
};

pub const IMDB_DISCOVER_GRAPHQL_PRIMARY_URL: &str = "https://caching.graphql.imdb.com/";
pub const IMDB_DISCOVER_GRAPHQL_FALLBACK_URL: &str = "https://api.graphql.imdb.com/";
pub const IMDB_DISCOVER_TIMEOUT_SECS: u64 = 6;
pub const IMDB_DISCOVER_CACHE_TTL_SECS: u64 = 30 * 60;
pub const IMDB_DISCOVER_DEFAULT_LIMIT: usize = 48;
const IMDB_DISCOVER_CACHE_MAX_ENTRIES: usize = 128;

/// Browser User-Agent paired with mandatory `x-imdb-client-name: imdb-web-next` header
/// (omitting `x-imdb-client-name` triggers CloudFront HTTP 403).
const IMDB_DISCOVER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

const IMDB_ADVANCED_TITLE_SEARCH_QUERY: &str = r#"query AdvSearch($first: Int!, $after: String, $constraints: AdvancedTitleSearchConstraints, $sort: AdvancedTitleSearchSort) {
  advancedTitleSearch(first: $first, after: $after, constraints: $constraints, sort: $sort) {
    total
    pageInfo {
      hasNextPage
      endCursor
    }
    edges {
      node {
        title {
          id
          titleText { text }
          titleType { id }
          releaseYear { year endYear }
          primaryImage { url }
          ratingsSummary { aggregateRating voteCount }
          plot { plotText { plainText } }
          titleGenres { genres { genre { text } } }
          runtime { seconds }
        }
      }
    }
  }
}"#;

// ============================================================================
// CURATED 16 DISCOVER THEMES (LIVE-VERIFIED IMDB KEYWORD SLUGS)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoverTheme {
    PostApocalyptic,
    Dystopia,
    Survival,
    ZombieOutbreak,
    CyberpunkAi,
    TimeTravel,
    SpaceSciFi,
    PsychThriller,
    CrimeMafia,
    Heist,
    DetectiveMystery,
    DarkFantasy,
    PrisonEscape,
    TrueStory,
    WarHistory,
    Anime,
}

impl DiscoverTheme {
    pub const ALL: &'static [DiscoverTheme] = &[
        DiscoverTheme::PostApocalyptic,
        DiscoverTheme::Dystopia,
        DiscoverTheme::Survival,
        DiscoverTheme::ZombieOutbreak,
        DiscoverTheme::CyberpunkAi,
        DiscoverTheme::TimeTravel,
        DiscoverTheme::SpaceSciFi,
        DiscoverTheme::PsychThriller,
        DiscoverTheme::CrimeMafia,
        DiscoverTheme::Heist,
        DiscoverTheme::DetectiveMystery,
        DiscoverTheme::DarkFantasy,
        DiscoverTheme::PrisonEscape,
        DiscoverTheme::TrueStory,
        DiscoverTheme::WarHistory,
        DiscoverTheme::Anime,
    ];

    pub fn id_str(self) -> &'static str {
        match self {
            DiscoverTheme::PostApocalyptic => "post-apocalyptic",
            DiscoverTheme::Dystopia => "dystopia",
            DiscoverTheme::Survival => "survival",
            DiscoverTheme::ZombieOutbreak => "zombie-outbreak",
            DiscoverTheme::CyberpunkAi => "cyberpunk-ai",
            DiscoverTheme::TimeTravel => "time-travel",
            DiscoverTheme::SpaceSciFi => "space-scifi",
            DiscoverTheme::PsychThriller => "psych-thriller",
            DiscoverTheme::CrimeMafia => "crime-mafia",
            DiscoverTheme::Heist => "heist",
            DiscoverTheme::DetectiveMystery => "detective-mystery",
            DiscoverTheme::DarkFantasy => "dark-fantasy",
            DiscoverTheme::PrisonEscape => "prison-escape",
            DiscoverTheme::TrueStory => "true-story",
            DiscoverTheme::WarHistory => "war-history",
            DiscoverTheme::Anime => "anime",
        }
    }

    pub fn label_tr(self) -> &'static str {
        match self {
            DiscoverTheme::PostApocalyptic => "Post-Apokaliptik",
            DiscoverTheme::Dystopia => "Distopya",
            DiscoverTheme::Survival => "Hayatta Kalma",
            DiscoverTheme::ZombieOutbreak => "Zombi & Salgın",
            DiscoverTheme::CyberpunkAi => "Siberpunk & YZ",
            DiscoverTheme::TimeTravel => "Zaman Yolculuğu",
            DiscoverTheme::SpaceSciFi => "Uzay & Galaksi",
            DiscoverTheme::PsychThriller => "Psikolojik Gerilim",
            DiscoverTheme::CrimeMafia => "Mafya & Suç",
            DiscoverTheme::Heist => "Soygun & Plan",
            DiscoverTheme::DetectiveMystery => "Dedektif & Gizem",
            DiscoverTheme::DarkFantasy => "Karanlık Fantastik",
            DiscoverTheme::PrisonEscape => "Hapishane & Kaçış",
            DiscoverTheme::TrueStory => "Gerçek Hikaye",
            DiscoverTheme::WarHistory => "Savaş & Tarih",
            DiscoverTheme::Anime => "Anime",
        }
    }

    pub fn short_desc_tr(self) -> &'static str {
        match self {
            DiscoverTheme::PostApocalyptic => "Yıkım sonrası çorak dünyalar ve yeni düzen",
            DiscoverTheme::Dystopia => "Baskıcı rejimler ve karanlık gelecekler",
            DiscoverTheme::Survival => "Doğa ve felaketlere karşı yaşam mücadelesi",
            DiscoverTheme::ZombieOutbreak => "Salgın, virüs ve zombi istilası",
            DiscoverTheme::CyberpunkAi => "Yapay zeka, neon şehirler ve teknoloji",
            DiscoverTheme::TimeTravel => "Zaman döngüleri ve paralel evrenler",
            DiscoverTheme::SpaceSciFi => "Galaksiler arası keşif ve uzay destanları",
            DiscoverTheme::PsychThriller => "Zihin oyunları, gerilim ve ters köşeler",
            DiscoverTheme::CrimeMafia => "Yeraltı aileleri, karteller ve güç savaşları",
            DiscoverTheme::Heist => "Zekice kurgulanmış büyük soygun planları",
            DiscoverTheme::DetectiveMystery => "Cinayet soruşturmaları ve karanlık sırlar",
            DiscoverTheme::DarkFantasy => "Gotik diyarlar, büyü ve karanlık efsaneler",
            DiscoverTheme::PrisonEscape => "Yüksek güvenlikli hapishaneler ve kaçış",
            DiscoverTheme::TrueStory => "Gerçek olaylardan ve hayatlardan uyarlananlar",
            DiscoverTheme::WarHistory => "Tarihi cepheler, strateji ve epik savaşlar",
            DiscoverTheme::Anime => "Japon animasyon başyapıtları ve popüler seriler",
        }
    }

    /// Live-verified IMDb `keywordConstraint.anyKeywords` slugs for each theme.
    pub fn imdb_keywords(self) -> &'static [&'static str] {
        match self {
            DiscoverTheme::PostApocalyptic => &[
                "post-apocalypse",
                "post-apocalyptic-future",
                "post-apocalyptic-wasteland",
            ],
            DiscoverTheme::Dystopia => &["dystopia", "dystopian-future"],
            DiscoverTheme::Survival => &["survival"],
            DiscoverTheme::ZombieOutbreak => &["zombie-apocalypse", "zombie", "pandemic"],
            DiscoverTheme::CyberpunkAi => &["cyberpunk", "artificial-intelligence"],
            DiscoverTheme::TimeTravel => &["time-travel"],
            DiscoverTheme::SpaceSciFi => &["space-opera", "outer-space"],
            DiscoverTheme::PsychThriller => &["psychological-thriller"],
            DiscoverTheme::CrimeMafia => &["mafia", "organized-crime", "gangster"],
            DiscoverTheme::Heist => &["heist"],
            DiscoverTheme::DetectiveMystery => {
                &["detective", "murder-investigation", "murder-mystery"]
            }
            DiscoverTheme::DarkFantasy => &["dark-fantasy", "sword-and-sorcery"],
            DiscoverTheme::PrisonEscape => &["escape-from-prison", "prison"],
            DiscoverTheme::TrueStory => &["based-on-true-story"],
            DiscoverTheme::WarHistory => &["world-war-two", "historical-drama", "battle"],
            DiscoverTheme::Anime => &["anime"],
        }
    }

    /// Optional IMDb `genreConstraint.anyGenreIds` used when a theme maps natively to IMDb genres
    /// (verified live: `"war"` has 0 keyword hits, whereas `anyGenreIds: ["War", "History"]` covers all).
    pub fn imdb_any_genres(self) -> &'static [&'static str] {
        match self {
            DiscoverTheme::WarHistory => &["War", "History"],
            _ => &[],
        }
    }

    /// Loose case-/Turkish-insensitive parser accepting `id_str`, snake_case, Turkish labels,
    /// and common English/Turkish aliases (e.g. `"post-apocalyptic"`, `"post_apocalyptic"`,
    /// `"Post-Apokaliptik"`, `"kıyamet sonrası"`, `"zaman yolculuğu"`).
    pub fn from_str_loose(raw: &str) -> Option<Self> {
        let folded = fold_concept_text(raw);
        if folded.is_empty() {
            return None;
        }
        let compact = folded.replace(' ', "");
        for &theme in Self::ALL {
            let id_folded = fold_concept_text(theme.id_str());
            let label_folded = fold_concept_text(theme.label_tr());
            if folded == id_folded
                || folded == label_folded
                || compact == id_folded.replace(' ', "")
                || compact == label_folded.replace(' ', "")
            {
                return Some(theme);
            }
        }
        match folded.as_str() {
            "post apocalypse"
            | "postapocalyptic"
            | "postapokaliptik"
            | "kiyamet sonrasi"
            | "kiyamet"
            | "apokaliptik"
            | "apocalypse"
            | "wasteland" => Some(DiscoverTheme::PostApocalyptic),
            "distopik" | "dystopian" => Some(DiscoverTheme::Dystopia),
            "hayatta kalma" | "yasam mucadelesi" => Some(DiscoverTheme::Survival),
            "zombi" | "zombie" | "salgin" | "pandemi" | "outbreak" | "zombie apocalypse" => {
                Some(DiscoverTheme::ZombieOutbreak)
            }
            "siberpunk"
            | "cyberpunk"
            | "yapay zeka"
            | "ai"
            | "yz"
            | "artificial intelligence" => Some(DiscoverTheme::CyberpunkAi),
            "zaman yolculugu" | "zaman dongusu" | "time loop" | "timetravel" => {
                Some(DiscoverTheme::TimeTravel)
            }
            "uzay" | "galaksi" | "space" | "space opera" | "outer space" | "space scifi" => {
                Some(DiscoverTheme::SpaceSciFi)
            }
            "psikolojik gerilim"
            | "psikolojik"
            | "psychological thriller"
            | "mind bending"
            | "akil oyunlari" => Some(DiscoverTheme::PsychThriller),
            "mafya" | "suc" | "gangster" | "kartel" | "organized crime" | "mafia" | "crime" => {
                Some(DiscoverTheme::CrimeMafia)
            }
            "soygun" | "plan" | "banka soygunu" => Some(DiscoverTheme::Heist),
            "dedektif"
            | "gizem"
            | "polisiye"
            | "cinayet"
            | "detective"
            | "mystery"
            | "murder mystery" => Some(DiscoverTheme::DetectiveMystery),
            "karanlik fantastik" | "dark fantasy" | "gotik" => Some(DiscoverTheme::DarkFantasy),
            "hapishane" | "kacis" | "hapishaneden kacis" | "prison" | "escape from prison" => {
                Some(DiscoverTheme::PrisonEscape)
            }
            "gercek hikaye"
            | "gercek olay"
            | "biyografi"
            | "based on true story"
            | "true story" => Some(DiscoverTheme::TrueStory),
            "savas" | "tarih" | "tarihi" | "war" | "history" | "world war two" | "ww2" => {
                Some(DiscoverTheme::WarHistory)
            }
            "japon animasyon" | "manga" => Some(DiscoverTheme::Anime),
            _ => None,
        }
    }
}

// ============================================================================
// QUERY, PAGE & CONCEPT SEARCH TYPES
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdvancedDiscoverQuery {
    /// `"movie"`, `"series"`, or `"all"`.
    pub media_type: String,
    pub genre: Option<String>,
    /// Optional additional IMDb genres:
    /// - Combined with `genre` into `allGenreIds` when `genre` is `Some(...)`.
    /// - Sent as `anyGenreIds` when `genre` is `None`.
    #[serde(default)]
    pub extra_genres: Vec<String>,
    pub theme: Option<DiscoverTheme>,
    pub custom_keyword: Option<String>,
    pub year_range: DiscoverYearRange,
    pub min_imdb: Option<f32>,
    /// Optional explicit IMDb `ratingsCountRange.min` override (e.g. `Some(5000)` for taste rails).
    #[serde(default)]
    pub min_votes_override: Option<u64>,
    pub sort: DiscoverSort,
    pub after_cursor: Option<String>,
    pub limit: usize,
}

impl Default for AdvancedDiscoverQuery {
    fn default() -> Self {
        Self {
            media_type: "all".to_string(),
            genre: None,
            extra_genres: Vec::new(),
            theme: None,
            custom_keyword: None,
            year_range: DiscoverYearRange::All,
            min_imdb: None,
            min_votes_override: None,
            sort: DiscoverSort::Recommended,
            after_cursor: None,
            limit: IMDB_DISCOVER_DEFAULT_LIMIT,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AdvancedDiscoverPage {
    pub items: Vec<MetaSummary>,
    pub total: Option<u64>,
    pub next_cursor: Option<String>,
    pub has_next_page: bool,
    pub source_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConceptMatch {
    pub label_tr: String,
    pub theme: Option<DiscoverTheme>,
    pub imdb_keywords: Vec<String>,
    pub imdb_genres: Vec<String>,
    pub suggested_media_type: Option<String>,
    pub cleaned_query: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SmartSearchResult {
    pub items: Vec<MetaSummary>,
    pub concept_label_tr: Option<String>,
    pub concept_theme: Option<DiscoverTheme>,
    pub suggested_media_type: Option<String>,
}

// ============================================================================
// TURKISH & ENGLISH SMART CONCEPT / KEYWORD RESOLVER (50+ PHRASES)
// ============================================================================

/// Turkish-aware text folding: maps `İ/I/ı -> i`, `Ş/ş -> s`, `Ğ/ğ -> g`, `Ü/ü -> u`,
/// `Ö/ö -> o`, `Ç/ç -> c`, turns separators (`-`, `/`, `_`, `&`, punctuation) into spaces,
/// and collapses repeated whitespace.
pub fn fold_concept_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        let mapped = match ch {
            'İ' | 'I' | 'ı' => Some('i'),
            'Ş' | 'ş' => Some('s'),
            'Ğ' | 'ğ' => Some('g'),
            'Ü' | 'ü' => Some('u'),
            'Ö' | 'ö' => Some('o'),
            'Ç' | 'ç' => Some('c'),
            c if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
            c if c.is_alphabetic() => c.to_lowercase().next(),
            _ => None,
        };
        match mapped {
            Some(c) => {
                out.push(c);
                prev_space = false;
            }
            None => {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            }
        }
    }
    out.trim().to_string()
}

const SERIES_HINT_TOKENS: &[&str] = &[
    "dizi",
    "diziler",
    "dizileri",
    "dizisi",
    "dizilerini",
    "dizilerine",
    "dizilerden",
    "series",
    "miniseries",
    "tv",
    "show",
    "shows",
    "sezon",
    "sezonluk",
];

const MOVIE_HINT_TOKENS: &[&str] = &[
    "film",
    "filmler",
    "filmleri",
    "filmi",
    "filmlerini",
    "filmlerine",
    "filmlerden",
    "movie",
    "movies",
    "sinema",
];

const FILLER_TOKENS: &[&str] = &[
    "dizi",
    "diziler",
    "dizileri",
    "dizisi",
    "dizilerini",
    "dizilerine",
    "dizilerden",
    "film",
    "filmler",
    "filmleri",
    "filmi",
    "filmlerini",
    "filmlerine",
    "filmlerden",
    "movie",
    "movies",
    "series",
    "miniseries",
    "tv",
    "show",
    "shows",
    "sinema",
    "mini",
    "dunyasinda",
    "dunyada",
    "dunyasi",
    "gecen",
    "geciyor",
    "konulu",
    "konusu",
    "temali",
    "tarzi",
    "tarzinda",
    "turunde",
    "turu",
    "turleri",
    "gibi",
    "benzeri",
    "benzer",
    "izle",
    "izlemek",
    "istiyorum",
    "onerileri",
    "onerisi",
    "oneri",
    "listesi",
    "en",
    "iyi",
    "iyiler",
    "guzel",
    "yeni",
    "guncel",
    "populer",
    "ve",
    "ile",
    "olan",
    "hakkinda",
    "uzerine",
    "best",
    "top",
    "good",
    "great",
    "watch",
    "about",
    "with",
    "the",
    "in",
    "set",
    "world",
    "style",
    "like",
    "theme",
    "themed",
    "genre",
];

struct ConceptRule {
    phrases: &'static [&'static str],
    label_tr: &'static str,
    theme: Option<DiscoverTheme>,
    keywords: &'static [&'static str],
    genres: &'static [&'static str],
}

const CONCEPT_RULES: &[ConceptRule] = &[
    // 1. Post-Apocalyptic
    ConceptRule {
        phrases: &[
            "post apokaliptik",
            "postapokaliptik",
            "post apocalyptic",
            "postapocalyptic",
            "post apocalypse",
            "postapocalypse",
            "kiyamet sonrasi",
            "kiyamet",
            "apokaliptik",
            "apocalypse",
            "apocalyptic",
            "corak dunya",
            "nukleer kiyamet",
            "nukleer savas sonrasi",
            "wasteland",
            "medeniye cokusu",
            "medeniyet cokusu",
        ],
        label_tr: "Post-Apokaliptik",
        theme: Some(DiscoverTheme::PostApocalyptic),
        keywords: &[
            "post-apocalypse",
            "post-apocalyptic-future",
            "post-apocalyptic-wasteland",
        ],
        genres: &[],
    },
    // 2. Dystopia
    ConceptRule {
        phrases: &[
            "distopya",
            "distopik",
            "dystopia",
            "dystopian",
            "dystopian future",
            "karanlik gelecek",
            "baskici rejim",
            "totaliter",
        ],
        label_tr: "Distopya",
        theme: Some(DiscoverTheme::Dystopia),
        keywords: &["dystopia", "dystopian-future"],
        genres: &[],
    },
    // 3. Survival
    ConceptRule {
        phrases: &[
            "hayatta kalma",
            "yasam mucadelesi",
            "survival",
            "issiz ada",
            "vahsi doga",
            "felaket",
            "disaster",
        ],
        label_tr: "Hayatta Kalma",
        theme: Some(DiscoverTheme::Survival),
        keywords: &["survival"],
        genres: &[],
    },
    // 4. Zombie & Outbreak
    ConceptRule {
        phrases: &[
            "zombi",
            "zombiler",
            "zombi salgini",
            "zombi kiyameti",
            "zombie",
            "zombies",
            "zombie apocalypse",
            "salgin",
            "pandemi",
            "pandemic",
            "virus",
            "virüs",
            "outbreak",
            "karantina",
        ],
        label_tr: "Zombi & Salgın",
        theme: Some(DiscoverTheme::ZombieOutbreak),
        keywords: &["zombie-apocalypse", "zombie", "pandemic"],
        genres: &[],
    },
    // 5. Cyberpunk & AI
    ConceptRule {
        phrases: &[
            "siberpunk",
            "cyberpunk",
            "yapay zeka",
            "artificial intelligence",
            "robot",
            "robotlar",
            "android",
            "siber",
            "hacker",
            "sanal gerceklik",
        ],
        label_tr: "Siberpunk & YZ",
        theme: Some(DiscoverTheme::CyberpunkAi),
        keywords: &["cyberpunk", "artificial-intelligence"],
        genres: &[],
    },
    // 6. Time Travel
    ConceptRule {
        phrases: &[
            "zaman yolculugu",
            "zamanda yolculuk",
            "zaman dongusu",
            "zaman makinesi",
            "time travel",
            "timetravel",
            "time loop",
            "paralel evren",
            "multiverse",
            "coklu evren",
        ],
        label_tr: "Zaman Yolculuğu",
        theme: Some(DiscoverTheme::TimeTravel),
        keywords: &["time-travel"],
        genres: &[],
    },
    // 7. Space & Galaxy
    ConceptRule {
        phrases: &[
            "uzay",
            "uzay gemisi",
            "galaksi",
            "gezegen",
            "uzayli",
            "uzaylilar",
            "astronot",
            "outer space",
            "space opera",
            "space scifi",
            "space",
            "alien",
            "aliens",
        ],
        label_tr: "Uzay & Galaksi",
        theme: Some(DiscoverTheme::SpaceSciFi),
        keywords: &["space-opera", "outer-space"],
        genres: &[],
    },
    // 8. Psychological Thriller
    ConceptRule {
        phrases: &[
            "psikolojik gerilim",
            "psikolojik",
            "psychological thriller",
            "psychological",
            "akil oyunlari",
            "zihin oyunlari",
            "ters kose",
            "mind bending",
            "mind bender",
            "plot twist",
            "gerilim",
            "thriller",
        ],
        label_tr: "Psikolojik Gerilim",
        theme: Some(DiscoverTheme::PsychThriller),
        keywords: &["psychological-thriller"],
        genres: &[],
    },
    // 9. Crime & Mafia
    ConceptRule {
        phrases: &[
            "mafya",
            "mafia",
            "gangster",
            "kartel",
            "cartel",
            "organize suc",
            "organized crime",
            "suc",
            "yeralti",
            "cete",
            "yakuza",
        ],
        label_tr: "Mafya & Suç",
        theme: Some(DiscoverTheme::CrimeMafia),
        keywords: &["mafia", "organized-crime", "gangster"],
        genres: &[],
    },
    // 10. Heist
    ConceptRule {
        phrases: &[
            "soygun",
            "banka soygunu",
            "buyuk soygun",
            "heist",
            "hirsizlik",
            "dolandiricilik",
            "con artist",
        ],
        label_tr: "Soygun & Plan",
        theme: Some(DiscoverTheme::Heist),
        keywords: &["heist"],
        genres: &[],
    },
    // 11. Detective & Mystery
    ConceptRule {
        phrases: &[
            "dedektif",
            "detective",
            "polisiye",
            "cinayet",
            "cinayet gizemi",
            "sorusturma",
            "murder mystery",
            "murder investigation",
            "whodunit",
            "gizem",
            "mystery",
        ],
        label_tr: "Dedektif & Gizem",
        theme: Some(DiscoverTheme::DetectiveMystery),
        keywords: &["detective", "murder-investigation", "murder-mystery"],
        genres: &[],
    },
    // 12. Dark Fantasy
    ConceptRule {
        phrases: &[
            "karanlik fantastik",
            "dark fantasy",
            "gotik",
            "gothic",
            "buyucu",
            "ejderha",
            "ejderhalar",
            "fantastik",
            "fantasy",
        ],
        label_tr: "Karanlık Fantastik",
        theme: Some(DiscoverTheme::DarkFantasy),
        keywords: &["dark-fantasy", "sword-and-sorcery"],
        genres: &[],
    },
    // 13. Prison & Escape
    ConceptRule {
        phrases: &[
            "hapishane",
            "hapishaneden kacis",
            "hapishane kacis",
            "cezaevi",
            "prison",
            "prison escape",
            "escape from prison",
            "kacis",
        ],
        label_tr: "Hapishane & Kaçış",
        theme: Some(DiscoverTheme::PrisonEscape),
        keywords: &["escape-from-prison", "prison"],
        genres: &[],
    },
    // 14. True Story
    ConceptRule {
        phrases: &[
            "gercek hikaye",
            "gercek hikayeler",
            "gercek olay",
            "gercek olaylar",
            "gercek yasam",
            "biyografi",
            "biyografik",
            "true story",
            "based on true story",
            "biography",
        ],
        label_tr: "Gerçek Hikaye",
        theme: Some(DiscoverTheme::TrueStory),
        keywords: &["based-on-true-story"],
        genres: &[],
    },
    // 15. War & History
    ConceptRule {
        phrases: &[
            "savas",
            "ikinci dunya savasi",
            "birinci dunya savasi",
            "tarih",
            "tarihi",
            "tarihsel",
            "war",
            "world war",
            "world war two",
            "ww2",
            "history",
            "historical",
            "askeri",
        ],
        label_tr: "Savaş & Tarih",
        theme: Some(DiscoverTheme::WarHistory),
        keywords: &["world-war-two", "historical-drama", "battle"],
        genres: &["War", "History"],
    },
    // 16. Anime
    ConceptRule {
        phrases: &["anime", "animeler", "japon animasyon", "shonen", "seinen", "isekai"],
        label_tr: "Anime",
        theme: Some(DiscoverTheme::Anime),
        keywords: &["anime"],
        genres: &[],
    },
    // Extra high-value concepts (non-enum curated topics!)
    ConceptRule {
        phrases: &["vampir", "vampirler", "vampire", "vampires", "dracula"],
        label_tr: "Vampir & Gotik",
        theme: None,
        keywords: &["vampire"],
        genres: &[],
    },
    ConceptRule {
        phrases: &["kurt adam", "werewolf", "werewolves"],
        label_tr: "Kurt Adam & Doğaüstü",
        theme: None,
        keywords: &["werewolf"],
        genres: &[],
    },
    ConceptRule {
        phrases: &[
            "seri katil",
            "seri katiller",
            "serial killer",
            "serial killers",
            "psikopat",
        ],
        label_tr: "Seri Katil",
        theme: None,
        keywords: &["serial-killer"],
        genres: &[],
    },
    ConceptRule {
        phrases: &[
            "orta cag",
            "ortacag",
            "medieval",
            "sovalye",
            "viking",
            "vikingler",
            "vikings",
            "krallik",
        ],
        label_tr: "Orta Çağ & Epik",
        theme: None,
        keywords: &["medieval", "sword-and-sorcery"],
        genres: &[],
    },
    ConceptRule {
        phrases: &[
            "super kahraman",
            "superkahraman",
            "superhero",
            "superheroes",
            "cizgi roman",
        ],
        label_tr: "Süper Kahraman",
        theme: None,
        keywords: &["superhero"],
        genres: &[],
    },
    ConceptRule {
        phrases: &["bilim kurgu", "bilimkurgu", "scifi", "sci fi", "science fiction"],
        label_tr: "Bilim Kurgu",
        theme: None,
        keywords: &[],
        genres: &["Sci-Fi"],
    },
    ConceptRule {
        phrases: &["korku", "horror", "korkunc", "urpertici", "slasher", "hayalet", "seytan"],
        label_tr: "Korku",
        theme: None,
        keywords: &[],
        genres: &["Horror"],
    },
    ConceptRule {
        phrases: &["ajan", "casus", "casusluk", "espionage", "spy", "istihbarat"],
        label_tr: "Ajan & Casusluk",
        theme: None,
        keywords: &["espionage", "spy"],
        genres: &[],
    },
    ConceptRule {
        phrases: &["samuray", "samurai", "ninja", "dovus sanatlari", "martial arts"],
        label_tr: "Samuray & Dövüş Sanatları",
        theme: None,
        keywords: &["martial-arts", "samurai"],
        genres: &[],
    },
    ConceptRule {
        phrases: &["korsan", "korsanlar", "pirate", "pirates"],
        label_tr: "Korsan & Deniz",
        theme: None,
        keywords: &["pirate"],
        genres: &[],
    },
    ConceptRule {
        phrases: &["western", "kovboy", "vahsi bati"],
        label_tr: "Western",
        theme: None,
        keywords: &[],
        genres: &["Western"],
    },
    ConceptRule {
        phrases: &["komedi", "comedy", "komik", "mizah", "sitcom"],
        label_tr: "Komedi",
        theme: None,
        keywords: &[],
        genres: &["Comedy"],
    },
    ConceptRule {
        phrases: &["romantik komedi", "rom com", "romcom"],
        label_tr: "Romantik Komedi",
        theme: None,
        keywords: &["romantic-comedy"],
        genres: &["Romance", "Comedy"],
    },
    ConceptRule {
        phrases: &["romantik", "ask", "romance"],
        label_tr: "Romantik",
        theme: None,
        keywords: &[],
        genres: &["Romance"],
    },
    ConceptRule {
        phrases: &["aksiyon", "action", "macera", "adventure"],
        label_tr: "Aksiyon & Macera",
        theme: None,
        keywords: &[],
        genres: &["Action", "Adventure"],
    },
    ConceptRule {
        phrases: &["belgesel", "documentary"],
        label_tr: "Belgesel",
        theme: None,
        keywords: &[],
        genres: &["Documentary"],
    },
    ConceptRule {
        phrases: &["animasyon", "animation", "cizgi film"],
        label_tr: "Animasyon",
        theme: None,
        keywords: &[],
        genres: &["Animation"],
    },
    ConceptRule {
        phrases: &["dogaustu", "supernatural", "paranormal"],
        label_tr: "Doğaüstü & Paranormal",
        theme: None,
        keywords: &["supernatural"],
        genres: &[],
    },
    ConceptRule {
        phrases: &["spor", "boks", "futbol", "yaris", "formula"],
        label_tr: "Spor",
        theme: None,
        keywords: &[],
        genres: &["Sport"],
    },
    ConceptRule {
        phrases: &["avukat", "mahkeme", "hukuk", "courtroom", "legal drama"],
        label_tr: "Hukuk & Mahkeme",
        theme: None,
        keywords: &["courtroom", "lawyer"],
        genres: &[],
    },
    ConceptRule {
        phrases: &["hastane", "doktor", "tibbi", "medical drama"],
        label_tr: "Hastane & Tıp",
        theme: None,
        keywords: &["hospital", "doctor"],
        genres: &[],
    },
    ConceptRule {
        phrases: &["uzay kolonisi", "mars", "ay", "astronomi"],
        label_tr: "Uzay & Mars",
        theme: Some(DiscoverTheme::SpaceSciFi),
        keywords: &["outer-space", "mars", "space-opera"],
        genres: &[],
    },
    ConceptRule {
        phrases: &["kore", "korece", "kdrama", "k drama"],
        label_tr: "Kore Yapımları",
        theme: None,
        keywords: &["korean-drama", "south-korea"],
        genres: &[],
    },
];

/// Resolves natural Turkish or English topic/theme search queries (e.g. `"post apokaliptik diziler"`,
/// `"kıyamet sonrası"`, `"zaman yolculuğu"`, `"vampir filmleri"`, `"seri katil"`) into verified
/// IMDb keywords/genres plus an optional media-type hint (`"movie"` / `"series"`).
///
/// Strictly avoids false positives on normal title searches (e.g. `"Fallout"`, `"Prison Break"`,
/// `"War Dogs"`, `"Star Wars"`, `"tt12637874"`).
pub fn resolve_concept_keywords(query: &str) -> Option<ConceptMatch> {
    let trimmed = query.trim();
    if trimmed.is_empty() || extract_imdb_id(trimmed).is_some() {
        return None;
    }

    let folded = fold_concept_text(trimmed);
    if folded.is_empty() {
        return None;
    }

    let raw_tokens: Vec<&str> = folded.split_whitespace().collect();
    let has_series_hint = raw_tokens.iter().any(|t| SERIES_HINT_TOKENS.contains(t));
    let has_movie_hint = raw_tokens.iter().any(|t| MOVIE_HINT_TOKENS.contains(t));
    let suggested_media_type = match (has_series_hint, has_movie_hint) {
        (true, false) => Some("series".to_string()),
        (false, true) => Some("movie".to_string()),
        _ => None,
    };

    let content_tokens: Vec<&str> = raw_tokens
        .iter()
        .copied()
        .filter(|t| !FILLER_TOKENS.contains(t))
        .collect();
    if content_tokens.is_empty() {
        return None;
    }
    let cleaned_query = content_tokens.join(" ");

    // Fast exact match against curated phrases (highest precision)
    for rule in CONCEPT_RULES {
        if rule.phrases.iter().any(|&p| p == cleaned_query) {
            return Some(ConceptMatch {
                label_tr: rule.label_tr.to_string(),
                theme: rule.theme,
                imdb_keywords: rule.keywords.iter().map(|s| (*s).to_string()).collect(),
                imdb_genres: rule.genres.iter().map(|s| (*s).to_string()).collect(),
                suggested_media_type,
                cleaned_query,
            });
        }
    }

    // Compound concept match: allow combining 2+ curated concepts ONLY when 100% of
    // non-filler tokens are covered by matched concept phrases (so e.g.
    // "post apokaliptik hayatta kalma dizileri" matches, while "prison break" or "war dogs" does NOT!)
    let mut covered = vec![false; content_tokens.len()];
    let mut matched_rules: Vec<&ConceptRule> = Vec::new();
    let mut pos = 0usize;

    while pos < content_tokens.len() {
        let mut best_match: Option<(usize, &ConceptRule)> = None;
        for end in (pos + 1..=content_tokens.len()).rev() {
            let span = content_tokens[pos..end].join(" ");
            if let Some(rule) = CONCEPT_RULES
                .iter()
                .find(|r| r.phrases.iter().any(|&p| p == span))
            {
                best_match = Some((end, rule));
                break;
            }
        }
        if let Some((end, rule)) = best_match {
            for flag in &mut covered[pos..end] {
                *flag = true;
            }
            if !matched_rules.iter().any(|r| r.label_tr == rule.label_tr) {
                matched_rules.push(rule);
            }
            pos = end;
        } else {
            return None;
        }
    }

    if matched_rules.is_empty() || !covered.iter().all(|&c| c) {
        return None;
    }

    let primary = matched_rules[0];
    let theme = matched_rules.iter().find_map(|r| r.theme);
    let mut imdb_keywords = Vec::new();
    let mut imdb_genres = Vec::new();
    for rule in &matched_rules {
        for &kw in rule.keywords {
            if !imdb_keywords.iter().any(|k| k == kw) {
                imdb_keywords.push(kw.to_string());
            }
        }
        for &g in rule.genres {
            if !imdb_genres.iter().any(|x| x == g) {
                imdb_genres.push(g.to_string());
            }
        }
    }
    let label_tr = if matched_rules.len() == 1 {
        primary.label_tr.to_string()
    } else {
        matched_rules
            .iter()
            .take(2)
            .map(|r| r.label_tr)
            .collect::<Vec<_>>()
            .join(" · ")
    };

    Some(ConceptMatch {
        label_tr,
        theme,
        imdb_keywords,
        imdb_genres,
        suggested_media_type,
        cleaned_query,
    })
}

/// Normalizes a raw user topic into an IMDb keyword slug, rewriting live-verified zero-result
/// traps (`post-apocalyptic` -> `post-apocalypse`, `dystopian` -> `dystopia`, etc.).
pub fn slugify_imdb_keyword(raw: &str) -> Option<String> {
    let folded = fold_concept_text(raw);
    if folded.is_empty() {
        return None;
    }
    let slug = folded.replace(' ', "-");
    let rewritten = match slug.as_str() {
        "post-apocalyptic" | "postapocalyptic" => "post-apocalypse",
        "dystopian" => "dystopia",
        "prison-escape" | "prison-break" => "escape-from-prison",
        "mind-bender" => "mind-bending",
        other => other,
    };
    Some(rewritten.to_string())
}

// ============================================================================
// 30-MIN THREAD-SAFE IN-MEMORY DISCOVER CACHE
// ============================================================================

#[derive(Debug, Clone)]
struct CachedDiscoverPage {
    page: AdvancedDiscoverPage,
    cached_at: Instant,
}

fn discover_cache() -> &'static RwLock<HashMap<String, CachedDiscoverPage>> {
    static CACHE: OnceLock<RwLock<HashMap<String, CachedDiscoverPage>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Clears the 30-minute in-memory IMDb advanced discovery cache (primarily for tests / manual refresh).
pub fn clear_discover_cache() {
    discover_cache().write().clear();
}

fn normalized_query_cache_key(query: &AdvancedDiscoverQuery) -> String {
    let mt = normalize_media_type(&query.media_type);
    let genre = query
        .genre
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let extra_genres = sanitize_genre_list(&query.extra_genres, 8)
        .into_iter()
        .map(|g| g.to_ascii_lowercase())
        .collect::<Vec<_>>()
        .join(",");
    let theme = query.theme.map(|t| t.id_str()).unwrap_or_default();
    let kw = query
        .custom_keyword
        .as_deref()
        .map(fold_concept_text)
        .unwrap_or_default();
    let min_imdb = query
        .min_imdb
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| format!("{:.1}", v))
        .unwrap_or_default();
    let min_votes = query
        .min_votes_override
        .map(|v| v.to_string())
        .unwrap_or_default();
    let cursor = query.after_cursor.as_deref().map(str::trim).unwrap_or_default();
    let limit = query.limit.clamp(1, 50);
    let date_cap = if matches!(
        query.year_range,
        DiscoverYearRange::Recent2025_2026 | DiscoverYearRange::Decade2020s
    ) || query.sort == DiscoverSort::NewestDesc
    {
        Utc::now().date_naive().format("%Y-%m-%d").to_string()
    } else {
        String::new()
    };
    format!(
        "mt={mt}|g={genre}|eg={extra_genres}|th={theme}|kw={kw}|yr={:?}|imdb={min_imdb}|mv={min_votes}|sort={:?}|cur={cursor}|lim={limit}|cap={date_cap}",
        query.year_range, query.sort
    )
}

fn get_cached_discover_page(key: &str) -> Option<AdvancedDiscoverPage> {
    let ttl = Duration::from_secs(IMDB_DISCOVER_CACHE_TTL_SECS);
    let guard = discover_cache().read();
    let entry = guard.get(key)?;
    if entry.cached_at.elapsed() < ttl {
        Some(entry.page.clone())
    } else {
        None
    }
}

fn put_cached_discover_page(key: String, page: AdvancedDiscoverPage) {
    let ttl = Duration::from_secs(IMDB_DISCOVER_CACHE_TTL_SECS);
    let mut guard = discover_cache().write();
    guard.retain(|_, v| v.cached_at.elapsed() < ttl);
    if guard.len() >= IMDB_DISCOVER_CACHE_MAX_ENTRIES && !guard.contains_key(&key) {
        if let Some(oldest_key) = guard
            .iter()
            .min_by_key(|(_, v)| v.cached_at)
            .map(|(k, _)| k.clone())
        {
            guard.remove(&oldest_key);
        }
    }
    guard.insert(
        key,
        CachedDiscoverPage {
            page,
            cached_at: Instant::now(),
        },
    );
}

// ============================================================================
// POOLED HTTP/2 + IPv4 IMDB GRAPHQL CLIENT (SIMULTANEOUS MIRROR RACE)
// ============================================================================

fn discover_pooled_http2_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(IMDB_DISCOVER_TIMEOUT_SECS))
            .user_agent(IMDB_DISCOVER_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

fn discover_pooled_http1_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .http1_only()
            .pool_max_idle_per_host(4)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(IMDB_DISCOVER_TIMEOUT_SECS))
            .user_agent(IMDB_DISCOVER_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

async fn post_single_discover_graphql(
    client: &'static reqwest::Client,
    url: &'static str,
    body_bytes: Vec<u8>,
) -> Result<Value> {
    let resp = client
        .post(url)
        .timeout(Duration::from_secs(IMDB_DISCOVER_TIMEOUT_SECS))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::ACCEPT, "application/json")
        .header("x-imdb-client-name", "imdb-web-next")
        .body(body_bytes)
        .send()
        .await
        .map_err(|e| anyhow!("IMDb advancedTitleSearch POST {url} failed: {e:#}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(anyhow!(
            "HTTP {} from IMDb advancedTitleSearch {url}",
            status.as_u16()
        ));
    }
    let val: Value = resp.json().await?;
    if val
        .get("data")
        .and_then(|d| d.get("advancedTitleSearch"))
        .is_none()
    {
        if let Some(msg) = val
            .get("errors")
            .and_then(|e| e.as_array())
            .and_then(|arr| arr.first())
            .and_then(|err| err.get("message"))
            .and_then(|m| m.as_str())
        {
            return Err(anyhow!("IMDb GraphQL error: {msg}"));
        }
        return Err(anyhow!(
            "missing data.advancedTitleSearch in response from {url}"
        ));
    }
    Ok(val)
}

async fn post_imdb_advanced_search_fast(variables: Value) -> Result<Value> {
    let payload = json!({
        "operationName": "AdvSearch",
        "query": IMDB_ADVANCED_TITLE_SEARCH_QUERY,
        "variables": variables,
    });
    let body_bytes = serde_json::to_vec(&payload)?;

    let plan: [(&'static str, &'static reqwest::Client, u64); 4] = [
        (
            IMDB_DISCOVER_GRAPHQL_PRIMARY_URL,
            discover_pooled_http2_client(),
            0,
        ),
        (
            IMDB_DISCOVER_GRAPHQL_FALLBACK_URL,
            discover_pooled_http2_client(),
            0,
        ),
        (
            IMDB_DISCOVER_GRAPHQL_PRIMARY_URL,
            discover_pooled_http1_client(),
            950,
        ),
        (
            IMDB_DISCOVER_GRAPHQL_FALLBACK_URL,
            discover_pooled_http1_client(),
            1000,
        ),
    ];

    let probes: Vec<_> = plan
        .into_iter()
        .map(|(url, client, delay_ms)| {
            let bytes = body_bytes.clone();
            Box::pin(async move {
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                post_single_discover_graphql(client, url, bytes).await
            })
        })
        .collect();

    tokio::time::timeout(
        Duration::from_secs(IMDB_DISCOVER_TIMEOUT_SECS),
        async move {
            match select_ok(probes).await {
                Ok((val, _remaining)) => Ok(val),
                Err(last_err) => Err(anyhow!(
                    "all IMDb advancedTitleSearch mirrors failed: {last_err}"
                )),
            }
        },
    )
    .await
    .map_err(|_| {
        anyhow!("IMDb advancedTitleSearch timed out after {IMDB_DISCOVER_TIMEOUT_SECS}s")
    })?
}

// ============================================================================
// PURE GRAPHQL VARIABLE BUILDER & PARSER (100% UNIT-TESTABLE OFFLINE)
// ============================================================================

fn normalize_media_type(mt: &str) -> &'static str {
    let lower = mt.trim().to_ascii_lowercase();
    match lower.as_str() {
        "movie" | "movies" => "movie",
        "series" | "tv" | "tvseries" => "series",
        _ => "all",
    }
}

fn title_type_ids_for_media_type(mt: &str) -> &'static [&'static str] {
    match normalize_media_type(mt) {
        "movie" => &["movie"],
        "series" => &["tvSeries", "tvMiniSeries"],
        _ => &["movie", "tvSeries", "tvMiniSeries"],
    }
}

fn release_date_range_for_query(
    yr: DiscoverYearRange,
    sort: DiscoverSort,
    today: NaiveDate,
) -> Option<(Option<&'static str>, String)> {
    let today_str = today.format("%Y-%m-%d").to_string();
    let cap_end = |max_end: &str| -> String {
        if today_str.as_str() < max_end {
            today_str.clone()
        } else {
            max_end.to_string()
        }
    };
    match yr {
        DiscoverYearRange::All => {
            if sort == DiscoverSort::NewestDesc {
                Some((None, today_str))
            } else {
                None
            }
        }
        DiscoverYearRange::Recent2025_2026 => Some((Some("2025-01-01"), cap_end("2026-12-31"))),
        DiscoverYearRange::Years2023_2024 => Some((Some("2023-01-01"), cap_end("2024-12-31"))),
        DiscoverYearRange::Decade2020s => Some((Some("2020-01-01"), cap_end("2029-12-31"))),
        DiscoverYearRange::Decade2010s => Some((Some("2010-01-01"), cap_end("2019-12-31"))),
        DiscoverYearRange::Decade2000s => Some((Some("2000-01-01"), cap_end("2009-12-31"))),
        DiscoverYearRange::Classics => Some((Some("1920-01-01"), cap_end("1999-12-31"))),
    }
}

fn sort_to_imdb_graphql(sort: DiscoverSort) -> Value {
    match sort {
        // VERIFIED LIVE: POPULARITY ASC puts #1 most popular title first!
        DiscoverSort::Recommended => json!({ "sortBy": "POPULARITY", "sortOrder": "ASC" }),
        DiscoverSort::ImdbDesc => json!({ "sortBy": "USER_RATING", "sortOrder": "DESC" }),
        DiscoverSort::NewestDesc => json!({ "sortBy": "RELEASE_DATE", "sortOrder": "DESC" }),
        DiscoverSort::TitleAsc => json!({ "sortBy": "TITLE_REGIONAL", "sortOrder": "ASC" }),
    }
}

fn sanitize_genre_list(genres: &[String], max_count: usize) -> Vec<String> {
    let mut out = Vec::new();
    for raw in genres {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
            continue;
        }
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
        {
            out.push(trimmed.to_string());
            if out.len() >= max_count {
                break;
            }
        }
    }
    out
}

/// Builds the exact verified `advancedTitleSearch` GraphQL `variables` payload for `query`,
/// capping open-ended / recent release date ranges dynamically to `Utc::now().date_naive()`.
pub fn build_advanced_discover_variables(query: &AdvancedDiscoverQuery) -> Value {
    build_advanced_discover_variables_as_of(query, Utc::now().date_naive())
}

/// Deterministic date-parameterized builder behind [`build_advanced_discover_variables`].
pub fn build_advanced_discover_variables_as_of(
    query: &AdvancedDiscoverQuery,
    today: NaiveDate,
) -> Value {
    let first = query.limit.clamp(1, 50) as i64;
    let mt = normalize_media_type(&query.media_type);
    let mut constraints = Map::new();

    constraints.insert(
        "titleTypeConstraint".to_string(),
        json!({ "anyTitleTypeIds": title_type_ids_for_media_type(mt) }),
    );

    let explicit_genre = query
        .genre
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
        .map(String::from);
    let clean_extra_genres = sanitize_genre_list(&query.extra_genres, 8);

    let mut any_keywords: Vec<String> = Vec::new();
    let mut any_genres: Vec<String> = Vec::new();
    let mut concept_only_genres: Vec<String> = Vec::new();

    if let Some(theme) = query.theme {
        let theme_genres = theme.imdb_any_genres();
        if !theme_genres.is_empty() && explicit_genre.is_none() && clean_extra_genres.is_empty() {
            for &g in theme_genres {
                if !any_genres.iter().any(|x| x.eq_ignore_ascii_case(g)) {
                    any_genres.push(g.to_string());
                }
            }
        } else {
            for &kw in theme.imdb_keywords() {
                if !any_keywords.iter().any(|k| k == kw) {
                    any_keywords.push(kw.to_string());
                }
            }
        }
    }

    if let Some(raw_custom) = query
        .custom_keyword
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(concept) = resolve_concept_keywords(raw_custom) {
            let concept_is_genre_only = concept.imdb_keywords.is_empty();
            for kw in concept.imdb_keywords {
                if !any_keywords.iter().any(|k| k == &kw) {
                    any_keywords.push(kw);
                }
            }
            if concept_is_genre_only {
                for g in concept.imdb_genres {
                    if !concept_only_genres
                        .iter()
                        .any(|x| x.eq_ignore_ascii_case(&g))
                    {
                        concept_only_genres.push(g);
                    }
                }
            }
        } else {
            for part in raw_custom.split(',') {
                if let Some(slug) = slugify_imdb_keyword(part) {
                    if !any_keywords.iter().any(|k| k == &slug) {
                        any_keywords.push(slug);
                    }
                }
            }
        }
    }

    let mut has_multi_genre_intersection = false;
    if let Some(g) = explicit_genre {
        let mut all_genres = vec![g];
        for extra in &clean_extra_genres {
            if !all_genres
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(extra))
            {
                all_genres.push(extra.clone());
            }
        }
        for cg in &concept_only_genres {
            if !all_genres
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(cg))
            {
                all_genres.push(cg.clone());
            }
        }
        has_multi_genre_intersection = all_genres.len() > 1;
        constraints.insert(
            "genreConstraint".to_string(),
            json!({ "allGenreIds": all_genres }),
        );
    } else {
        for extra in &clean_extra_genres {
            if !any_genres
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(extra))
            {
                any_genres.push(extra.clone());
            }
        }
        for cg in &concept_only_genres {
            if !any_genres
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(cg))
            {
                any_genres.push(cg.clone());
            }
        }
        if !any_genres.is_empty() {
            constraints.insert(
                "genreConstraint".to_string(),
                json!({ "anyGenreIds": any_genres }),
            );
        }
    }

    if !any_keywords.is_empty() {
        constraints.insert(
            "keywordConstraint".to_string(),
            json!({ "anyKeywords": any_keywords }),
        );
    }

    if let Some((start_opt, end)) =
        release_date_range_for_query(query.year_range, query.sort, today)
    {
        let mut range = Map::new();
        if let Some(start) = start_opt {
            if start <= end.as_str() {
                range.insert("start".to_string(), json!(start));
            }
        }
        range.insert("end".to_string(), json!(end));
        constraints.insert(
            "releaseDateConstraint".to_string(),
            json!({ "releaseDateRange": Value::Object(range) }),
        );
    }

    // Sensible vote-count floor prevents 0-vote / 3-vote noise from polluting results.
    let is_narrow = query.theme.is_some()
        || has_multi_genre_intersection
        || query
            .custom_keyword
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
    let is_very_recent = matches!(query.year_range, DiscoverYearRange::Recent2025_2026);
    let min_imdb_clean: Option<f64> = query
        .min_imdb
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| (((v as f64).clamp(1.0, 9.9) * 10.0).round()) / 10.0);

    let mut rating_constraint = Map::new();
    if let Some(min_r) = min_imdb_clean {
        rating_constraint.insert("aggregateRatingRange".to_string(), json!({ "min": min_r }));
    }

    let min_votes: Option<u64> = if let Some(override_votes) = query.min_votes_override {
        (override_votes > 0).then_some(override_votes)
    } else if min_imdb_clean.is_some() || query.sort == DiscoverSort::ImdbDesc {
        Some(if is_very_recent {
            if is_narrow {
                300
            } else {
                1000
            }
        } else if is_narrow {
            1000
        } else if mt == "movie" {
            10_000
        } else {
            5_000
        })
    } else if query.sort == DiscoverSort::NewestDesc {
        Some(if is_narrow { 300 } else { 500 })
    } else if !is_narrow {
        Some(if is_very_recent { 300 } else { 1_000 })
    } else if query.theme.is_some() {
        Some(if is_very_recent { 150 } else { 300 })
    } else {
        None
    };

    if let Some(mv) = min_votes {
        rating_constraint.insert("ratingsCountRange".to_string(), json!({ "min": mv }));
    }

    if !rating_constraint.is_empty() {
        constraints.insert(
            "userRatingsConstraint".to_string(),
            Value::Object(rating_constraint),
        );
    }

    let mut vars = Map::new();
    vars.insert("first".to_string(), json!(first));
    if let Some(cursor) = query
        .after_cursor
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        vars.insert("after".to_string(), json!(cursor));
    }
    vars.insert("constraints".to_string(), Value::Object(constraints));
    vars.insert("sort".to_string(), sort_to_imdb_graphql(query.sort));
    Value::Object(vars)
}

/// Rewrites raw 500KB–3MB IMDb `primaryImage.url` (`._V1_.jpg`) into crisp ~22KB
/// `._V1_QL75_UX380_.jpg` thumbnails (22× bandwidth savings verified live!).
pub fn resize_imdb_poster_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.contains("._V1_.") && !trimmed.contains("_UX") {
        trimmed.replacen("._V1_.", "._V1_QL75_UX380_.", 1)
    } else {
        trimmed.to_string()
    }
}

fn map_imdb_title_type(raw_type: Option<&str>, fallback_media_type: &str) -> String {
    match raw_type.map(str::trim) {
        Some("tvSeries" | "tvMiniSeries" | "tvShort" | "tvSpecial" | "tvEpisode") => {
            "series".to_string()
        }
        Some("movie" | "tvMovie" | "video" | "short") => "movie".to_string(),
        _ => {
            if fallback_media_type.eq_ignore_ascii_case("series") {
                "series".to_string()
            } else {
                "movie".to_string()
            }
        }
    }
}

fn format_discover_source_label(query: &AdvancedDiscoverQuery) -> String {
    if let Some(theme) = query.theme {
        return format!("IMDb · {}", theme.label_tr());
    }
    if let Some(raw_kw) = query
        .custom_keyword
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(concept) = resolve_concept_keywords(raw_kw) {
            return format!("IMDb · {}", concept.label_tr);
        }
        return format!("IMDb · {raw_kw}");
    }
    if let Some(g) = query
        .genre
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
    {
        let extras = sanitize_genre_list(&query.extra_genres, 3);
        let mut labels = vec![g.to_string()];
        for eg in extras {
            if !labels.iter().any(|x| x.eq_ignore_ascii_case(&eg)) {
                labels.push(eg);
            }
        }
        return format!("IMDb · {}", labels.join(" + "));
    }
    let extras = sanitize_genre_list(&query.extra_genres, 3);
    if !extras.is_empty() {
        return format!("IMDb · {}", extras.join(" · "));
    }
    "IMDb Gelişmiş".to_string()
}

/// Pure offline parser mapping an IMDb `advancedTitleSearch` GraphQL JSON response
/// into [`AdvancedDiscoverPage`] (ignoring `extensions.entitlements` DENY telemetry).
pub fn parse_imdb_advanced_discover_response(
    json: &Value,
    fallback_media_type: &str,
    source_label: impl Into<String>,
) -> Result<AdvancedDiscoverPage> {
    let search = json
        .get("data")
        .and_then(|d| d.get("advancedTitleSearch"))
        .filter(|v| v.is_object())
        .ok_or_else(|| {
            if let Some(msg) = json
                .get("errors")
                .and_then(|e| e.as_array())
                .and_then(|arr| arr.first())
                .and_then(|err| err.get("message"))
                .and_then(|m| m.as_str())
            {
                anyhow!("IMDb advancedTitleSearch error: {msg}")
            } else {
                anyhow!("missing data.advancedTitleSearch in IMDb response")
            }
        })?;

    let total = search.get("total").and_then(|v| v.as_u64());
    let page_info = search.get("pageInfo");
    let has_next_page = page_info
        .and_then(|p| p.get("hasNextPage"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let next_cursor = page_info
        .and_then(|p| p.get("endCursor"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let mut items = Vec::new();
    let mut seen_ids = HashSet::new();
    if let Some(edges) = search.get("edges").and_then(|e| e.as_array()) {
        for edge in edges {
            let Some(title) = edge.get("node").and_then(|n| n.get("title")) else {
                continue;
            };
            let Some(id) = title
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
            else {
                continue;
            };
            let Some(name) = title
                .get("titleText")
                .and_then(|t| t.get("text"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
            else {
                continue;
            };

            let raw_type = title
                .get("titleType")
                .and_then(|t| t.get("id"))
                .and_then(|v| v.as_str());
            let media_type = map_imdb_title_type(raw_type, fallback_media_type);
            let dedup_key = format!("{media_type}:{id}");
            if !seen_ids.insert(dedup_key) {
                continue;
            }

            let poster = title
                .get("primaryImage")
                .and_then(|p| p.get("url"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(resize_imdb_poster_url)
                .or_else(|| metahub_poster_url(&id));

            let background = metahub_background_url(&id);

            let description = title
                .get("plot")
                .and_then(|p| p.get("plotText"))
                .and_then(|pt| pt.get("plainText"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);

            let release_year_obj = title.get("releaseYear");
            let year_opt = release_year_obj
                .and_then(|ry| ry.get("year"))
                .and_then(|v| v.as_u64());
            let end_year_opt = release_year_obj
                .and_then(|ry| ry.get("endYear"))
                .and_then(|v| v.as_u64());
            let release_info = match (year_opt, end_year_opt) {
                (Some(y), Some(ey)) if ey > y => Some(format!("{y}–{ey}")),
                (Some(y), _) if media_type == "series" => Some(format!("{y}–")),
                (Some(y), _) => Some(y.to_string()),
                _ => None,
            };

            let imdb_rating = title
                .get("ratingsSummary")
                .and_then(|r| r.get("aggregateRating"))
                .and_then(|v| v.as_f64())
                .filter(|f| f.is_finite() && *f > 0.0)
                .map(|f| format!("{f:.1}"));

            let mut genres = Vec::new();
            if let Some(arr) = title
                .get("titleGenres")
                .and_then(|tg| tg.get("genres"))
                .and_then(|g| g.as_array())
            {
                for entry in arr {
                    if let Some(g_text) = entry
                        .get("genre")
                        .and_then(|g| g.get("text"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if !genres.iter().any(|existing: &String| existing == g_text) {
                            genres.push(g_text.to_string());
                            if genres.len() >= 4 {
                                break;
                            }
                        }
                    }
                }
            }

            let runtime = title
                .get("runtime")
                .and_then(|r| r.get("seconds"))
                .and_then(|v| v.as_u64())
                .filter(|&s| s >= 60)
                .map(|s| format!("{} min", (s + 30) / 60));

            items.push(MetaSummary {
                id,
                media_type,
                name,
                poster,
                background,
                logo: None,
                description,
                release_info,
                imdb_rating,
                genres,
                runtime,
            });
        }
    }

    Ok(AdvancedDiscoverPage {
        items,
        total,
        next_cursor: if has_next_page { next_cursor } else { None },
        has_next_page,
        source_label: source_label.into(),
    })
}

// ============================================================================
// PUBLIC ASYNC API: SERVER-SIDE DISCOVERY & SMART CONCEPT SEARCH
// ============================================================================

/// Executes live server-side IMDb `advancedTitleSearch` discovery with:
/// - 30-minute thread-safe in-memory cache keyed by normalized query
/// - Simultaneous HTTP/2+IPv4 mirror race (`caching.graphql.imdb.com` + `api.graphql.imdb.com`, 6s timeout)
/// - Full server-side Year/Period, Min IMDb + anti-noise vote floor, Genre, Theme/Keyword, Sort & cursor pagination.
pub async fn fetch_imdb_advanced_discover(
    query: &AdvancedDiscoverQuery,
) -> Result<AdvancedDiscoverPage> {
    let cache_key = normalized_query_cache_key(query);
    if let Some(cached) = get_cached_discover_page(&cache_key) {
        return Ok(cached);
    }

    let variables = build_advanced_discover_variables(query);
    let body = post_imdb_advanced_search_fast(variables).await?;
    let source_label = format_discover_source_label(query);
    let page = parse_imdb_advanced_discover_response(&body, &query.media_type, source_label)?;
    put_cached_discover_page(cache_key, page.clone());
    Ok(page)
}

/// Builds the primary taste-discovery query (`allGenreIds: [g1, g2]`, `min_imdb: 7.4`,
/// `min_votes: 5000`, `limit: 40`) for [`fetch_personalized_recommendations`].
pub fn build_personalized_primary_query(
    top_genres: &[String],
    preferred_era: Option<DiscoverYearRange>,
    media_type: &str,
) -> Option<AdvancedDiscoverQuery> {
    let clean = sanitize_genre_list(top_genres, 2);
    let primary_genre = clean.first()?.clone();
    let extra_genres = clean.into_iter().skip(1).collect();
    Some(AdvancedDiscoverQuery {
        media_type: normalize_media_type(media_type).to_string(),
        genre: Some(primary_genre),
        extra_genres,
        theme: None,
        custom_keyword: None,
        year_range: preferred_era.unwrap_or(DiscoverYearRange::All),
        min_imdb: Some(7.4),
        min_votes_override: Some(5_000),
        sort: DiscoverSort::Recommended,
        after_cursor: None,
        limit: 40,
    })
}

/// Builds the broadened fallback taste query (`anyGenreIds: [g1, g2, ...]`, `year_range: All`,
/// `min_imdb: 7.4`, `min_votes: 5000`, `limit: 40`) used whenever primary filtering yields `< 10` items.
pub fn build_personalized_fallback_query(
    top_genres: &[String],
    media_type: &str,
) -> Option<AdvancedDiscoverQuery> {
    let clean = sanitize_genre_list(top_genres, 3);
    if clean.is_empty() {
        return None;
    }
    Some(AdvancedDiscoverQuery {
        media_type: normalize_media_type(media_type).to_string(),
        genre: None,
        extra_genres: clean,
        theme: None,
        custom_keyword: None,
        year_range: DiscoverYearRange::All,
        min_imdb: Some(7.4),
        min_votes_override: Some(5_000),
        sort: DiscoverSort::Recommended,
        after_cursor: None,
        limit: 40,
    })
}

fn build_normalized_exclude_set(exclude_ids: &HashSet<String>) -> HashSet<String> {
    let mut out = HashSet::with_capacity(exclude_ids.len() * 2);
    for raw in exclude_ids {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        out.insert(trimmed.to_ascii_lowercase());
        if let Some(imdb) = extract_imdb_id(trimmed) {
            out.insert(imdb.to_ascii_lowercase());
        }
    }
    out
}

fn filter_personalized_candidates(
    items: Vec<MetaSummary>,
    normalized_excludes: &HashSet<String>,
    seen_ids: &mut HashSet<String>,
) -> Vec<MetaSummary> {
    let mut out = Vec::new();
    for item in items {
        let raw_lower = item.id.trim().to_ascii_lowercase();
        let canonical = extract_imdb_id(&item.id)
            .map(|tt| tt.to_ascii_lowercase())
            .unwrap_or_else(|| raw_lower.clone());
        if canonical.is_empty()
            || normalized_excludes.contains(&raw_lower)
            || normalized_excludes.contains(&canonical)
        {
            continue;
        }
        if seen_ids.insert(canonical) {
            out.push(item);
        }
    }
    out
}

/// Fetches personalized recommendations tailored to the local `TasteProfile`:
/// 1. Runs primary `allGenreIds` (`min_imdb: 7.4`, `min_votes: 5000`, `limit: 40`, respecting `preferred_era`).
/// 2. Excludes all IDs in `exclude_ids` (handling raw & IMDb `tt...` variants).
/// 3. If fewer than `10` candidates remain, automatically falls back to `anyGenreIds` (dropping era
///    restriction) and appends deduplicated matches so personalized rails are never sparse or empty.
pub async fn fetch_personalized_recommendations(
    top_genres: &[String],
    preferred_era: Option<DiscoverYearRange>,
    media_type: &str,
    exclude_ids: &HashSet<String>,
    limit: usize,
) -> Result<Vec<MetaSummary>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let Some(primary_q) = build_personalized_primary_query(top_genres, preferred_era, media_type)
    else {
        return Ok(Vec::new());
    };

    let normalized_excludes = build_normalized_exclude_set(exclude_ids);
    let mut seen_ids = HashSet::new();
    let mut results = Vec::new();
    let mut primary_err: Option<anyhow::Error> = None;

    match fetch_imdb_advanced_discover(&primary_q).await {
        Ok(page) => {
            results.extend(filter_personalized_candidates(
                page.items,
                &normalized_excludes,
                &mut seen_ids,
            ));
        }
        Err(err) => {
            primary_err = Some(err);
        }
    }

    if results.len() < 10 {
        if let Some(fallback_q) = build_personalized_fallback_query(top_genres, media_type) {
            match fetch_imdb_advanced_discover(&fallback_q).await {
                Ok(page) => {
                    results.extend(filter_personalized_candidates(
                        page.items,
                        &normalized_excludes,
                        &mut seen_ids,
                    ));
                }
                Err(fb_err) => {
                    if let Some(p_err) = primary_err {
                        return Err(anyhow!(
                            "personalized recommendations failed (primary: {p_err}; fallback: {fb_err})"
                        ));
                    }
                }
            }
        } else if let Some(p_err) = primary_err {
            return Err(p_err);
        }
    }

    results.truncate(limit);
    Ok(results)
}

fn build_concept_discover_query(concept: &ConceptMatch) -> AdvancedDiscoverQuery {
    AdvancedDiscoverQuery {
        media_type: concept
            .suggested_media_type
            .clone()
            .unwrap_or_else(|| "all".to_string()),
        genre: if concept.theme.is_none() && concept.imdb_keywords.is_empty() {
            concept.imdb_genres.first().cloned()
        } else {
            None
        },
        theme: concept.theme,
        custom_keyword: if concept.theme.is_none() && !concept.imdb_keywords.is_empty() {
            Some(concept.imdb_keywords.join(","))
        } else {
            None
        },
        year_range: DiscoverYearRange::All,
        min_imdb: None,
        sort: DiscoverSort::Recommended,
        after_cursor: None,
        limit: 40,
        ..Default::default()
    }
}

/// Stage-2 non-blocking concept enrichment helper:
/// Resolves Turkish/English concept phrases via [`resolve_concept_keywords`] and fetches
/// curated IMDb `advancedTitleSearch` results via [`fetch_imdb_advanced_discover`].
/// Returns `None` immediately (`0ms`) for literal title queries or if IMDb concept lookup fails.
pub async fn fetch_concept_discover_for_query(
    query: &str,
) -> Option<(ConceptMatch, Vec<MetaSummary>)> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let concept = resolve_concept_keywords(trimmed)?;
    let adv_query = build_concept_discover_query(&concept);
    match fetch_imdb_advanced_discover(&adv_query).await {
        Ok(page) if !page.items.is_empty() => Some((concept, page.items)),
        _ => None,
    }
}

/// Runs smart concept-aware search:
/// - Detects 50+ Turkish & English topic/theme phrases (`"post apokaliptik diziler"`, `"kıyamet sonrası"`,
///   `"zaman yolculuğu"`, `"vampir"`, `"seri katil"`, `"mafya"`, etc.) via [`resolve_concept_keywords`].
/// - Runs IMDb `advancedTitleSearch` concept discovery IN PARALLEL with `client.search_multi_source(addons, query)`.
/// - Returns concept-matched hits first (with full English synopses ready for proactive TR pre-warming!),
///   deduplicated seamlessly against title-match results.
pub async fn search_smart_with_concepts(
    client: &StremioClient,
    addons: &[InstalledAddon],
    query: &str,
) -> Result<SmartSearchResult> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(SmartSearchResult::default());
    }

    let Some(concept) = resolve_concept_keywords(trimmed) else {
        let items = client.search_multi_source(addons, trimmed).await?;
        return Ok(SmartSearchResult {
            items,
            concept_label_tr: None,
            concept_theme: None,
            suggested_media_type: None,
        });
    };

    let adv_query = build_concept_discover_query(&concept);

    let (concept_res, multi_res) = tokio::join!(
        fetch_imdb_advanced_discover(&adv_query),
        client.search_multi_source(addons, trimmed)
    );

    let concept_items = match concept_res {
        Ok(page) => page.items,
        Err(err) => {
            if let Ok(fallback_items) = multi_res {
                return Ok(SmartSearchResult {
                    items: fallback_items,
                    concept_label_tr: Some(concept.label_tr),
                    concept_theme: concept.theme,
                    suggested_media_type: concept.suggested_media_type,
                });
            }
            return Err(err);
        }
    };

    let multi_items = multi_res.unwrap_or_default();
    let mut merged = Vec::with_capacity(concept_items.len() + multi_items.len());
    let mut seen = HashSet::new();

    for item in concept_items {
        let key = format!("{}:{}", item.media_type.to_ascii_lowercase(), item.id);
        if seen.insert(key) {
            merged.push(item);
        }
    }

    // Append matching-type multi-source items first, then remaining non-duplicates
    if let Some(ref pref_mt) = concept.suggested_media_type {
        for item in multi_items
            .iter()
            .filter(|m| m.media_type.eq_ignore_ascii_case(pref_mt))
        {
            let key = format!("{}:{}", item.media_type.to_ascii_lowercase(), item.id);
            if seen.insert(key) {
                merged.push(item.clone());
            }
        }
        for item in multi_items
            .iter()
            .filter(|m| !m.media_type.eq_ignore_ascii_case(pref_mt))
        {
            let key = format!("{}:{}", item.media_type.to_ascii_lowercase(), item.id);
            if seen.insert(key) {
                merged.push(item.clone());
            }
        }
    } else {
        for item in multi_items {
            let key = format!("{}:{}", item.media_type.to_ascii_lowercase(), item.id);
            if seen.insert(key) {
                merged.push(item);
            }
        }
    }

    Ok(SmartSearchResult {
        items: merged,
        concept_label_tr: Some(concept.label_tr),
        concept_theme: concept.theme,
        suggested_media_type: concept.suggested_media_type,
    })
}

// ============================================================================
// UNIT TESTS + LIVE POST-APOCALYPTIC SMOKE TEST
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_16_discover_themes_have_labels_verified_keywords_and_loose_parsing() {
        assert_eq!(DiscoverTheme::ALL.len(), 16);
        let mut seen_ids = HashSet::new();
        for &theme in DiscoverTheme::ALL {
            assert!(
                seen_ids.insert(theme.id_str()),
                "duplicate DiscoverTheme id_str: {}",
                theme.id_str()
            );
            assert!(!theme.label_tr().is_empty());
            assert!(!theme.short_desc_tr().is_empty());
            assert!(
                !theme.imdb_keywords().is_empty(),
                "theme {:?} must have verified IMDb keywords",
                theme
            );
            assert_eq!(DiscoverTheme::from_str_loose(theme.id_str()), Some(theme));
            assert_eq!(DiscoverTheme::from_str_loose(theme.label_tr()), Some(theme));
            assert_eq!(
                DiscoverTheme::from_str_loose(&theme.id_str().replace('-', "_")),
                Some(theme)
            );
        }

        // Verify live-verified zero-result traps are NOT used in PostApocalyptic/Dystopia/PrisonEscape
        assert!(DiscoverTheme::PostApocalyptic
            .imdb_keywords()
            .contains(&"post-apocalypse"));
        assert!(!DiscoverTheme::PostApocalyptic
            .imdb_keywords()
            .contains(&"post-apocalyptic"));
        assert!(DiscoverTheme::Dystopia
            .imdb_keywords()
            .contains(&"dystopia"));
        assert!(DiscoverTheme::PrisonEscape
            .imdb_keywords()
            .contains(&"escape-from-prison"));
        assert_eq!(DiscoverTheme::WarHistory.imdb_any_genres(), &["War", "History"]);

        // Aliases & Turkish diacritics
        assert_eq!(
            DiscoverTheme::from_str_loose("kıyamet sonrası"),
            Some(DiscoverTheme::PostApocalyptic)
        );
        assert_eq!(
            DiscoverTheme::from_str_loose("ZAMAN YOLCULUĞU"),
            Some(DiscoverTheme::TimeTravel)
        );
        assert_eq!(
            DiscoverTheme::from_str_loose("yapay zeka"),
            Some(DiscoverTheme::CyberpunkAi)
        );
        assert_eq!(DiscoverTheme::from_str_loose("random-unknown-xyz"), None);
    }

    #[test]
    fn resolve_concept_keywords_turkish_english_and_zero_false_positives() {
        // Turkish "post apokaliptik diziler" -> PostApocalyptic + series hint
        let m1 = resolve_concept_keywords("post apokaliptik diziler").expect("match 1");
        assert_eq!(m1.theme, Some(DiscoverTheme::PostApocalyptic));
        assert_eq!(m1.label_tr, "Post-Apokaliptik");
        assert_eq!(m1.suggested_media_type.as_deref(), Some("series"));
        assert!(m1.imdb_keywords.iter().any(|k| k == "post-apocalypse"));

        // Turkish "post-apokaliptik dünyada geçen filmler" -> PostApocalyptic + movie hint
        let m2 = resolve_concept_keywords("post-apokaliptik dünyada geçen filmler")
            .expect("match 2");
        assert_eq!(m2.theme, Some(DiscoverTheme::PostApocalyptic));
        assert_eq!(m2.suggested_media_type.as_deref(), Some("movie"));

        // Turkish "kıyamet sonrası" -> PostApocalyptic + neutral media type
        let m3 = resolve_concept_keywords("kıyamet sonrası").expect("match 3");
        assert_eq!(m3.theme, Some(DiscoverTheme::PostApocalyptic));
        assert_eq!(m3.suggested_media_type, None);

        // Turkish "zaman yolculuğu"
        let m4 = resolve_concept_keywords("zaman yolculuğu").expect("match 4");
        assert_eq!(m4.theme, Some(DiscoverTheme::TimeTravel));
        assert_eq!(m4.imdb_keywords, vec!["time-travel"]);

        // Extra curated Turkish topics (non-enum)
        let m5 = resolve_concept_keywords("vampir dizileri").expect("match 5");
        assert_eq!(m5.label_tr, "Vampir & Gotik");
        assert_eq!(m5.imdb_keywords, vec!["vampire"]);
        assert_eq!(m5.suggested_media_type.as_deref(), Some("series"));

        let m6 = resolve_concept_keywords("seri katil filmleri").expect("match 6");
        assert_eq!(m6.imdb_keywords, vec!["serial-killer"]);
        assert_eq!(m6.suggested_media_type.as_deref(), Some("movie"));

        let m7 = resolve_concept_keywords("süper kahraman").expect("match 7");
        assert_eq!(m7.imdb_keywords, vec!["superhero"]);

        // Compound concept query
        let m8 = resolve_concept_keywords("post apokaliptik zombi dizileri").expect("match 8");
        assert_eq!(m8.theme, Some(DiscoverTheme::PostApocalyptic));
        assert_eq!(m8.suggested_media_type.as_deref(), Some("series"));
        assert!(m8.imdb_keywords.iter().any(|k| k == "post-apocalypse"));
        assert!(m8.imdb_keywords.iter().any(|k| k == "zombie"));

        // Literal movie/series titles & IMDb IDs MUST NOT falsely trigger concept hijacking!
        assert!(resolve_concept_keywords("Fallout").is_none());
        assert!(resolve_concept_keywords("The Last of Us").is_none());
        assert!(resolve_concept_keywords("Prison Break").is_none());
        assert!(resolve_concept_keywords("War Dogs").is_none());
        assert!(resolve_concept_keywords("Star Wars").is_none());
        assert!(resolve_concept_keywords("tt12637874").is_none());
        assert!(resolve_concept_keywords("   ").is_none());

        // Stage-2 helper returns None immediately (0ms, zero network) for empty or literal titles
        let rt = crate::tokio_runtime();
        assert!(rt.block_on(fetch_concept_discover_for_query("   ")).is_none());
        assert!(rt.block_on(fetch_concept_discover_for_query("Fallout")).is_none());
        assert!(rt.block_on(fetch_concept_discover_for_query("tt12637874")).is_none());
    }

    #[test]
    fn graphql_variable_builder_and_offline_response_parser() {
        let query = AdvancedDiscoverQuery {
            media_type: "series".to_string(),
            genre: Some("Sci-Fi".to_string()),
            theme: Some(DiscoverTheme::PostApocalyptic),
            custom_keyword: None,
            year_range: DiscoverYearRange::Decade2020s,
            min_imdb: Some(7.5),
            sort: DiscoverSort::Recommended,
            after_cursor: Some("cursor_abc".to_string()),
            limit: 48,
            ..Default::default()
        };
        let vars = build_advanced_discover_variables(&query);
        assert_eq!(vars["first"], 48);
        assert_eq!(vars["after"], "cursor_abc");
        assert_eq!(vars["sort"]["sortBy"], "POPULARITY");
        assert_eq!(vars["sort"]["sortOrder"], "ASC");
        assert_eq!(
            vars["constraints"]["titleTypeConstraint"]["anyTitleTypeIds"],
            json!(["tvSeries", "tvMiniSeries"])
        );
        assert_eq!(
            vars["constraints"]["genreConstraint"]["allGenreIds"],
            json!(["Sci-Fi"])
        );
        assert_eq!(
            vars["constraints"]["keywordConstraint"]["anyKeywords"][0],
            "post-apocalypse"
        );
        assert_eq!(
            vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]["start"],
            "2020-01-01"
        );
        assert_eq!(
            vars["constraints"]["userRatingsConstraint"]["aggregateRatingRange"]["min"],
            7.5
        );
        assert_eq!(
            vars["constraints"]["userRatingsConstraint"]["ratingsCountRange"]["min"],
            1000
        );

        // Sample realistic IMDb advancedTitleSearch JSON (including DENY entitlements telemetry!)
        let sample = json!({
            "data": {
                "advancedTitleSearch": {
                    "total": 519,
                    "pageInfo": {
                        "hasNextPage": true,
                        "endCursor": "eyJ0ZXN0IjoxfQ=="
                    },
                    "edges": [
                        {
                            "node": {
                                "title": {
                                    "id": "tt12637874",
                                    "titleText": { "text": "Fallout" },
                                    "titleType": { "id": "tvSeries" },
                                    "releaseYear": { "year": 2024, "endYear": null },
                                    "primaryImage": { "url": "https://m.media-amazon.com/images/M/MV5BTest._V1_.jpg" },
                                    "ratingsSummary": { "aggregateRating": 8.3, "voteCount": 310000 },
                                    "plot": { "plotText": { "plainText": "In a future, post-apocalyptic Los Angeles brought about by nuclear decimation, citizens must live in underground bunkers." } },
                                    "titleGenres": { "genres": [ { "genre": { "text": "Action" } }, { "genre": { "text": "Adventure" } }, { "genre": { "text": "Drama" } } ] },
                                    "runtime": { "seconds": 3600 }
                                }
                            }
                        },
                        {
                            "node": {
                                "title": {
                                    "id": "tt1392190",
                                    "titleText": { "text": "Mad Max: Fury Road" },
                                    "titleType": { "id": "movie" },
                                    "releaseYear": { "year": 2015, "endYear": null },
                                    "primaryImage": null,
                                    "ratingsSummary": { "aggregateRating": 8.1, "voteCount": 1150000 },
                                    "plot": { "plotText": { "plainText": "In a post-apocalyptic wasteland, a woman rebels against a tyrannical ruler." } },
                                    "titleGenres": { "genres": [ { "genre": { "text": "Action" } }, { "genre": { "text": "Sci-Fi" } } ] },
                                    "runtime": { "seconds": 7200 }
                                }
                            }
                        }
                    ]
                }
            },
            "extensions": {
                "entitlements": {
                    "fields": { "Query.advancedTitleSearch": "DENY", "Title.plot": "DENY" }
                }
            }
        });

        let page = parse_imdb_advanced_discover_response(&sample, "all", "IMDb · Post-Apokaliptik")
            .expect("parse advancedTitleSearch");
        assert_eq!(page.total, Some(519));
        assert!(page.has_next_page);
        assert_eq!(page.next_cursor.as_deref(), Some("eyJ0ZXN0IjoxfQ=="));
        assert_eq!(page.items.len(), 2);

        let fallout = &page.items[0];
        assert_eq!(fallout.id, "tt12637874");
        assert_eq!(fallout.media_type, "series");
        assert_eq!(fallout.name, "Fallout");
        assert_eq!(
            fallout.poster.as_deref(),
            Some("https://m.media-amazon.com/images/M/MV5BTest._V1_QL75_UX380_.jpg")
        );
        assert_eq!(
            fallout.background.as_deref(),
            Some("https://live.metahub.space/background/medium/tt12637874/img")
        );
        assert_eq!(fallout.imdb_rating.as_deref(), Some("8.3"));
        assert_eq!(fallout.release_info.as_deref(), Some("2024–"));
        assert_eq!(fallout.runtime.as_deref(), Some("60 min"));
        assert!(fallout
            .description
            .as_deref()
            .unwrap_or("")
            .contains("post-apocalyptic"));
        assert_eq!(fallout.genres, vec!["Action", "Adventure", "Drama"]);

        // Missing primaryImage falls back cleanly to Metahub poster URL
        let mad_max = &page.items[1];
        assert_eq!(mad_max.media_type, "movie");
        assert_eq!(
            mad_max.poster.as_deref(),
            Some("https://live.metahub.space/poster/medium/tt1392190/img")
        );
        assert_eq!(mad_max.release_info.as_deref(), Some("2015"));
        assert_eq!(mad_max.runtime.as_deref(), Some("120 min"));
    }

    #[test]
    fn multi_genre_all_and_any_variables_cache_keys_and_personalized_filtering() {
        let top = vec![
            "Sci-Fi".to_string(),
            "Thriller".to_string(),
            "Mystery".to_string(),
        ];

        // Primary personalized query uses allGenreIds (top 2), era, min_imdb 7.4, min_votes 5000, limit 40
        let primary_q = build_personalized_primary_query(
            &top,
            Some(DiscoverYearRange::Decade2020s),
            "series",
        )
        .expect("primary query");
        let primary_vars = build_advanced_discover_variables(&primary_q);
        assert_eq!(primary_vars["first"], 40);
        assert_eq!(
            primary_vars["constraints"]["genreConstraint"]["allGenreIds"],
            json!(["Sci-Fi", "Thriller"])
        );
        assert_eq!(
            primary_vars["constraints"]["userRatingsConstraint"]["aggregateRatingRange"]["min"],
            7.4
        );
        assert_eq!(
            primary_vars["constraints"]["userRatingsConstraint"]["ratingsCountRange"]["min"],
            5000
        );
        assert_eq!(
            primary_vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]["start"],
            "2020-01-01"
        );

        // Fallback personalized query uses anyGenreIds (up to 3), drops era restriction
        let fallback_q =
            build_personalized_fallback_query(&top, "series").expect("fallback query");
        let fallback_vars = build_advanced_discover_variables(&fallback_q);
        assert_eq!(
            fallback_vars["constraints"]["genreConstraint"]["anyGenreIds"],
            json!(["Sci-Fi", "Thriller", "Mystery"])
        );
        assert!(fallback_vars["constraints"]
            .get("releaseDateConstraint")
            .is_none());
        assert_eq!(
            fallback_vars["constraints"]["userRatingsConstraint"]["ratingsCountRange"]["min"],
            5000
        );

        // Cache keys stay distinct between single-genre, allGenreIds, anyGenreIds, and min_votes_override
        let single_q = AdvancedDiscoverQuery {
            media_type: "series".to_string(),
            genre: Some("Sci-Fi".to_string()),
            min_imdb: Some(7.4),
            limit: 40,
            ..Default::default()
        };
        let k_single = normalized_query_cache_key(&single_q);
        let k_primary = normalized_query_cache_key(&primary_q);
        let k_fallback = normalized_query_cache_key(&fallback_q);
        assert_ne!(k_single, k_primary);
        assert_ne!(k_primary, k_fallback);
        assert_ne!(k_single, k_fallback);

        // Backwards-compatible serde deserialization without new optional fields
        let legacy_json = json!({
            "media_type": "movie",
            "genre": "Drama",
            "theme": null,
            "custom_keyword": null,
            "year_range": "all",
            "min_imdb": 7.0,
            "sort": "recommended",
            "after_cursor": null,
            "limit": 24
        });
        let legacy_q: AdvancedDiscoverQuery =
            serde_json::from_value(legacy_json).expect("legacy query deser");
        assert!(legacy_q.extra_genres.is_empty());
        assert_eq!(legacy_q.min_votes_override, None);

        // Exclude filtering strips watched library IDs (both bare tt-id and prefixed) & deduplicates
        let mk_item = |id: &str, name: &str| MetaSummary {
            id: id.to_string(),
            media_type: "series".to_string(),
            name: name.to_string(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: None,
            imdb_rating: Some("8.2".to_string()),
            genres: vec!["Sci-Fi".to_string()],
            runtime: None,
        };
        let mut excludes = HashSet::new();
        excludes.insert("tt1111111".to_string());
        excludes.insert("series:tt2222222".to_string());
        let norm_ex = build_normalized_exclude_set(&excludes);
        let mut seen = HashSet::new();
        let filtered = filter_personalized_candidates(
            vec![
                mk_item("tt1111111", "Watched Show 1"),
                mk_item("tt2222222", "Watched Show 2"),
                mk_item("tt3333333", "Fresh Pick"),
                mk_item("tt3333333", "Fresh Pick Dup"),
            ],
            &norm_ex,
            &mut seen,
        );
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "tt3333333");
    }

    #[test]
    fn recent_2025_2026_and_newest_desc_cap_release_date_end_to_today() {
        let fixed_today = NaiveDate::from_ymd_opt(2026, 4, 20).unwrap();

        // 1. Recent2025_2026 caps end dynamically to `today` (never hardcoded "2026-12-31"!)
        let recent_q = AdvancedDiscoverQuery {
            media_type: "movie".to_string(),
            year_range: DiscoverYearRange::Recent2025_2026,
            sort: DiscoverSort::Recommended,
            ..Default::default()
        };
        let recent_vars = build_advanced_discover_variables_as_of(&recent_q, fixed_today);
        assert_eq!(
            recent_vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]["start"],
            "2025-01-01"
        );
        assert_eq!(
            recent_vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]["end"],
            "2026-04-20"
        );
        assert_ne!(
            recent_vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]["end"],
            "2026-12-31"
        );

        // Live Utc::now() wrapper must always cap `end <= today`
        let live_today_str = Utc::now().date_naive().format("%Y-%m-%d").to_string();
        let live_recent_vars = build_advanced_discover_variables(&recent_q);
        let live_end = live_recent_vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]
            ["end"]
            .as_str()
            .expect("Recent2025_2026 must include releaseDateRange.end");
        assert!(
            live_end <= live_today_str.as_str(),
            "Recent2025_2026 end {live_end} must be <= today {live_today_str}"
        );

        // 2. DiscoverSort::NewestDesc with YearRange::All MUST cap releaseDateRange.end <= today
        //    and enforce min_votes >= 300 (500 broad, 300 narrow)
        let newest_all_q = AdvancedDiscoverQuery {
            media_type: "movie".to_string(),
            year_range: DiscoverYearRange::All,
            sort: DiscoverSort::NewestDesc,
            ..Default::default()
        };
        let newest_all_vars = build_advanced_discover_variables_as_of(&newest_all_q, fixed_today);
        assert_eq!(
            newest_all_vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]["end"],
            "2026-04-20"
        );
        assert!(
            newest_all_vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]
                .get("start")
                .is_none()
        );
        assert!(
            newest_all_vars["constraints"]["userRatingsConstraint"]["ratingsCountRange"]["min"]
                .as_u64()
                .unwrap_or(0)
                >= 300
        );

        // Narrow NewestDesc (with theme) also enforces min_votes >= 300 and end <= today
        let newest_narrow_q = AdvancedDiscoverQuery {
            media_type: "series".to_string(),
            theme: Some(DiscoverTheme::PostApocalyptic),
            year_range: DiscoverYearRange::All,
            sort: DiscoverSort::NewestDesc,
            ..Default::default()
        };
        let newest_narrow_vars =
            build_advanced_discover_variables_as_of(&newest_narrow_q, fixed_today);
        assert_eq!(
            newest_narrow_vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]["end"],
            "2026-04-20"
        );
        assert!(
            newest_narrow_vars["constraints"]["userRatingsConstraint"]["ratingsCountRange"]["min"]
                .as_u64()
                .unwrap_or(0)
                >= 300
        );

        // 3. Decade2020s also caps end to today (never future "2029-12-31"!)
        let decade_q = AdvancedDiscoverQuery {
            media_type: "movie".to_string(),
            year_range: DiscoverYearRange::Decade2020s,
            sort: DiscoverSort::NewestDesc,
            ..Default::default()
        };
        let decade_vars = build_advanced_discover_variables_as_of(&decade_q, fixed_today);
        assert_eq!(
            decade_vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]["start"],
            "2020-01-01"
        );
        assert_eq!(
            decade_vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]["end"],
            "2026-04-20"
        );
    }

    #[test]
    fn custom_topic_genre_only_concept_merges_cleanly_with_explicit_genre() {
        // 1. Explicit genre "Action" + genre-only custom topic "korku" -> allGenreIds: ["Action", "Horror"]
        let q1 = AdvancedDiscoverQuery {
            media_type: "movie".to_string(),
            genre: Some("Action".to_string()),
            custom_keyword: Some("korku".to_string()),
            ..Default::default()
        };
        let v1 = build_advanced_discover_variables(&q1);
        assert_eq!(
            v1["constraints"]["genreConstraint"]["allGenreIds"],
            json!(["Action", "Horror"])
        );
        assert!(v1["constraints"].get("keywordConstraint").is_none());

        // 2. Explicit genre "Thriller" + genre-only custom topic "bilim kurgu" -> allGenreIds: ["Thriller", "Sci-Fi"]
        let q2 = AdvancedDiscoverQuery {
            media_type: "series".to_string(),
            genre: Some("Thriller".to_string()),
            custom_keyword: Some("bilim kurgu".to_string()),
            ..Default::default()
        };
        let v2 = build_advanced_discover_variables(&q2);
        assert_eq!(
            v2["constraints"]["genreConstraint"]["allGenreIds"],
            json!(["Thriller", "Sci-Fi"])
        );

        // 3. Explicit genre "Drama" + genre-only custom topic "komedi" -> allGenreIds: ["Drama", "Comedy"]
        let q3 = AdvancedDiscoverQuery {
            media_type: "movie".to_string(),
            genre: Some("Drama".to_string()),
            custom_keyword: Some("komedi".to_string()),
            ..Default::default()
        };
        let v3 = build_advanced_discover_variables(&q3);
        assert_eq!(
            v3["constraints"]["genreConstraint"]["allGenreIds"],
            json!(["Drama", "Comedy"])
        );

        // 4. Dedup case-insensitively when explicit genre matches custom topic genre
        let q4 = AdvancedDiscoverQuery {
            media_type: "movie".to_string(),
            genre: Some("Horror".to_string()),
            custom_keyword: Some("korku".to_string()),
            ..Default::default()
        };
        let v4 = build_advanced_discover_variables(&q4);
        assert_eq!(
            v4["constraints"]["genreConstraint"]["allGenreIds"],
            json!(["Horror"])
        );

        // 5. Theme + genre-only custom topic without explicit genre still preserves concept genre in anyGenreIds
        let q5 = AdvancedDiscoverQuery {
            media_type: "movie".to_string(),
            theme: Some(DiscoverTheme::PostApocalyptic),
            custom_keyword: Some("komedi".to_string()),
            ..Default::default()
        };
        let v5 = build_advanced_discover_variables(&q5);
        assert_eq!(
            v5["constraints"]["keywordConstraint"]["anyKeywords"][0],
            "post-apocalypse"
        );
        assert_eq!(
            v5["constraints"]["genreConstraint"]["anyGenreIds"],
            json!(["Comedy"])
        );

        // 6. Theme + explicit genre + genre-only custom topic preserves keywords AND merges allGenreIds
        let q6 = AdvancedDiscoverQuery {
            media_type: "movie".to_string(),
            genre: Some("Sci-Fi".to_string()),
            theme: Some(DiscoverTheme::PostApocalyptic),
            custom_keyword: Some("korku".to_string()),
            ..Default::default()
        };
        let v6 = build_advanced_discover_variables(&q6);
        assert_eq!(
            v6["constraints"]["keywordConstraint"]["anyKeywords"][0],
            "post-apocalypse"
        );
        assert_eq!(
            v6["constraints"]["genreConstraint"]["allGenreIds"],
            json!(["Sci-Fi", "Horror"])
        );
    }

    #[test]
    #[ignore = "live network smoke test for personalized taste recommendations"]
    fn live_personalized_recommendations_smoke() {
        let rt = crate::tokio_runtime();
        clear_discover_cache();
        let top_genres = vec!["Sci-Fi".to_string(), "Thriller".to_string()];
        let mut exclude = HashSet::new();
        exclude.insert("tt1856101".to_string()); // Blade Runner 2049
        let recs = rt
            .block_on(fetch_personalized_recommendations(
                &top_genres,
                None,
                "all",
                &exclude,
                20,
            ))
            .expect("live personalized recommendations");
        assert!(
            recs.len() >= 10,
            "expected >= 10 personalized recommendations, got {}",
            recs.len()
        );
        assert!(recs.iter().all(|m| m.id != "tt1856101"));
    }

    #[test]
    #[ignore = "live network smoke test for IMDb Post-Apocalyptic discovery & Turkish concept search"]
    fn live_post_apocalyptic_discover_and_turkish_concept_search_smoke() {
        let rt = crate::tokio_runtime();
        clear_discover_cache();

        // 1. Live Post-Apocalyptic Series (2020s, IMDb >= 7.0)
        let series_q = AdvancedDiscoverQuery {
            media_type: "series".to_string(),
            theme: Some(DiscoverTheme::PostApocalyptic),
            year_range: DiscoverYearRange::Decade2020s,
            min_imdb: Some(7.0),
            sort: DiscoverSort::Recommended,
            limit: 20,
            ..Default::default()
        };
        let t0 = Instant::now();
        let series_page = rt
            .block_on(fetch_imdb_advanced_discover(&series_q))
            .expect("live PostApocalyptic series fetch");
        let series_ms = t0.elapsed().as_millis();
        assert!(
            series_page.items.len() >= 10,
            "expected >= 10 Post-Apocalyptic series, got {}",
            series_page.items.len()
        );
        let series_titles: Vec<&str> = series_page.items.iter().map(|m| m.name.as_str()).collect();
        let iconic_series = ["Fallout", "The Last of Us", "Silo", "Station Eleven", "Paradise"];
        assert!(
            iconic_series
                .iter()
                .any(|icon| series_titles.iter().any(|t| t.eq_ignore_ascii_case(icon))),
            "expected iconic post-apocalyptic series in top results, got: {series_titles:?}"
        );
        assert!(
            series_page
                .items
                .iter()
                .all(|m| m.media_type == "series" && m.poster.is_some()),
            "every item must be series with poster"
        );
        assert!(
            series_page
                .items
                .iter()
                .filter(|m| m.description.is_some())
                .count()
                >= 8,
            "items must include full plot descriptions for proactive TR pre-warm"
        );

        // 2. Cache hit check (< 5ms)
        let t_cache = Instant::now();
        let cached_again = rt
            .block_on(fetch_imdb_advanced_discover(&series_q))
            .expect("cached PostApocalyptic series fetch");
        assert_eq!(cached_again.items.len(), series_page.items.len());
        assert!(
            t_cache.elapsed() < Duration::from_millis(20),
            "30-min cache hit must be instant"
        );

        // 3. Live Post-Apocalyptic ALL (movies + series) + cursor pagination check
        let all_q = AdvancedDiscoverQuery {
            media_type: "all".to_string(),
            theme: Some(DiscoverTheme::PostApocalyptic),
            sort: DiscoverSort::Recommended,
            limit: 24,
            ..Default::default()
        };
        let page1 = rt
            .block_on(fetch_imdb_advanced_discover(&all_q))
            .expect("live PostApocalyptic all page 1");
        assert!(page1.items.len() >= 15);
        assert!(page1.has_next_page && page1.next_cursor.is_some());
        let has_movies = page1.items.iter().any(|m| m.media_type == "movie");
        let has_series = page1.items.iter().any(|m| m.media_type == "series");
        assert!(
            has_movies && has_series,
            "all media_type must return both movies and series"
        );

        let page2_q = AdvancedDiscoverQuery {
            after_cursor: page1.next_cursor.clone(),
            ..all_q
        };
        let page2 = rt
            .block_on(fetch_imdb_advanced_discover(&page2_q))
            .expect("live PostApocalyptic all page 2");
        assert!(!page2.items.is_empty());
        let p1_ids: HashSet<&str> = page1.items.iter().map(|m| m.id.as_str()).collect();
        assert!(
            page2.items.iter().all(|m| !p1_ids.contains(m.id.as_str())),
            "page 2 cursor items must not overlap page 1"
        );

        // 4. Live Turkish concept search ("post apokaliptik diziler")
        let client = StremioClient::new();
        let smart = rt
            .block_on(search_smart_with_concepts(&client, &[], "post apokaliptik diziler"))
            .expect("live Turkish concept search");
        assert_eq!(smart.concept_label_tr.as_deref(), Some("Post-Apokaliptik"));
        assert_eq!(smart.concept_theme, Some(DiscoverTheme::PostApocalyptic));
        assert_eq!(smart.suggested_media_type.as_deref(), Some("series"));
        assert!(smart.items.len() >= 15);

        println!(
            "LIVE_POST_APOC_SERIES ({series_ms}ms, total={:?}): {:?}",
            series_page.total,
            &series_titles[..series_titles.len().min(10)]
        );
        println!(
            "LIVE_POST_APOC_ALL (total={:?}, p1={}, p2={}): {:?}",
            page1.total,
            page1.items.len(),
            page2.items.len(),
            page1
                .items
                .iter()
                .take(10)
                .map(|m| format!("{} ({}, {})", m.name, m.media_type, m.imdb_rating.as_deref().unwrap_or("-")))
                .collect::<Vec<_>>()
        );
        println!(
            "LIVE_CONCEPT_SEARCH_TR ('post apokaliptik diziler', {} items): {:?}",
            smart.items.len(),
            smart
                .items
                .iter()
                .take(8)
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>()
        );
    }
}
