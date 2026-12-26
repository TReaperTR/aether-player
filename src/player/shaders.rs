//! Bundled MPV GPU GLSL shaders and [`ShaderProfile`] management.
//!
//! All shaders use standard MPV user-shader hooks (`//!HOOK OUTPUT`, `//!BIND HOOKED`)
//! running post-scaling and post-HDR-tone-mapping in normalized display RGB, compatible
//! with both `vo=gpu-next` (libplacebo D3D11/Vulkan/OpenGL) and `vo=gpu` for SDR and HDR/DV.
//! They are embedded directly into the binary via `include_str!` and materialized to
//! `%APPDATA%\aether-gpui\shaders\` on startup so users never need manual shader packs.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Fast AMD FidelityFX-style Contrast Adaptive Sharpening (`<0.3ms` GPU).
pub const SHADER_CAS_SHARPEN_NAME: &str = "aether_cas_sharpen.glsl";
pub const SHADER_CAS_SHARPEN_SRC: &str =
    include_str!("../../assets/shaders/aether_cas_sharpen.glsl");

/// OLED cinema micro-contrast + shadow floor cleanup + subtle warm clarity (`<0.35ms` GPU).
pub const SHADER_CINEMA_CLARITY_NAME: &str = "aether_cinema_clarity.glsl";
pub const SHADER_CINEMA_CLARITY_SRC: &str =
    include_str!("../../assets/shaders/aether_cinema_clarity.glsl");

/// Fast GPU anime line darkening + edge sharpness + flat-area artifact cleanup (`<0.5ms` GPU).
pub const SHADER_ANIME_CRISP_NAME: &str = "aether_anime_crisp.glsl";
pub const SHADER_ANIME_CRISP_SRC: &str =
    include_str!("../../assets/shaders/aether_anime_crisp.glsl");

/// GPU shader & scaling profile for `libmpv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ShaderProfile {
    /// No shaders, fastest bilinear scaling, deband off — maximum raw FPS / lowest power.
    #[default]
    Off,
    /// Native 4K / HDR reference mastering: spline36 + mitchell + deband + dynamic HDR tone-mapping.
    Pure4kHdr,
    /// OLED cinema local micro-contrast + AMD CAS sharpening + spline36 + deband.
    #[serde(alias = "Cas")]
    CinemaClarity,
    /// GPU Anime line darkening + edge tightening + AMD CAS + spline36 + deband.
    #[serde(alias = "Anime4K", alias = "Anime4kFast")]
    AnimeCrisp,
    /// Lightweight AMD CAS sharpening with fast bilinear scaling (zero FPS hit on modest GPUs).
    Fast1080p,
}

impl ShaderProfile {
    /// Turkish display label for UI popovers & OSD.
    pub fn label_tr(self) -> &'static str {
        match self {
            Self::Off => "Kapalı",
            Self::Pure4kHdr => "Saf 4K / HDR",
            Self::CinemaClarity => "Sinema Netlik · CAS",
            Self::AnimeCrisp => "Anime4K Keskin",
            Self::Fast1080p => "Hızlı 1080p · CAS",
        }
    }

    /// English display label.
    pub fn label_en(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Pure4kHdr => "Pure 4K / HDR",
            Self::CinemaClarity => "Cinema Clarity · CAS",
            Self::AnimeCrisp => "Anime4K Crisp",
            Self::Fast1080p => "Fast 1080p · CAS",
        }
    }

    /// Compact Turkish badge label for top-bar pills.
    pub fn short_label_tr(self) -> &'static str {
        match self {
            Self::Off => "Kapalı",
            Self::Pure4kHdr => "Saf 4K",
            Self::CinemaClarity => "Sinema CAS",
            Self::AnimeCrisp => "Anime4K",
            Self::Fast1080p => "Hızlı CAS",
        }
    }

    /// Concise 1-line Turkish explanation for the Cinema Player GPU Shader popover.
    pub fn description_tr(self) -> &'static str {
        match self {
            Self::Off => "Shader kapalı · en düşük GPU yükü ve maksimum ham FPS",
            Self::Pure4kHdr => "Doğal 4K/HDR kalitesi · spline36, deband ve BT.2446a ton haritalama",
            Self::CinemaClarity => "AMD CAS netleştirme + OLED mikro-kontrast · canlı sinema detayı",
            Self::AnimeCrisp => "Çizgi koyulaştırma + kenar keskinleştirme + CAS · anime & animasyon",
            Self::Fast1080p => "Tek geçiş AMD CAS netleştirme · sıfır FPS kaybıyla keskin 1080p",
        }
    }

    /// Concise 1-line English explanation.
    pub fn description_en(self) -> &'static str {
        match self {
            Self::Off => "Shaders disabled · minimum GPU load and maximum raw FPS",
            Self::Pure4kHdr => "Reference 4K/HDR mastering · spline36, deband & BT.2446a tone-mapping",
            Self::CinemaClarity => "AMD CAS sharpen + OLED local micro-contrast · crisp cinema clarity",
            Self::AnimeCrisp => "GPU ink-line darkening + edge sharpening + CAS · anime & animation",
            Self::Fast1080p => "Single-pass AMD CAS sharpen · crisp 1080p with zero FPS drop",
        }
    }

    /// All 5 supported GPU shader profiles in UI presentation order.
    pub fn all() -> &'static [ShaderProfile] {
        &[
            Self::Off,
            Self::Pure4kHdr,
            Self::CinemaClarity,
            Self::AnimeCrisp,
            Self::Fast1080p,
        ]
    }

    /// Cycles to the next profile (useful for keyboard shortcuts or quick toggle).
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Pure4kHdr,
            Self::Pure4kHdr => Self::CinemaClarity,
            Self::CinemaClarity => Self::AnimeCrisp,
            Self::AnimeCrisp => Self::Fast1080p,
            Self::Fast1080p => Self::Off,
        }
    }

    /// Ordered bundled `.glsl` shader filenames activated by this profile.
    pub fn shader_filenames(self) -> &'static [&'static str] {
        match self {
            Self::Off | Self::Pure4kHdr => &[],
            Self::CinemaClarity => &[SHADER_CAS_SHARPEN_NAME, SHADER_CINEMA_CLARITY_NAME],
            Self::AnimeCrisp => &[SHADER_ANIME_CRISP_NAME, SHADER_CAS_SHARPEN_NAME],
            Self::Fast1080p => &[SHADER_CAS_SHARPEN_NAME],
        }
    }

    /// Canonical config string key for lossless persistence across all 5 shader profiles.
    pub fn as_config_key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Pure4kHdr => "pure_4k_hdr",
            Self::CinemaClarity => "cinema_clarity",
            Self::AnimeCrisp => "anime_crisp",
            Self::Fast1080p => "fast_1080p",
        }
    }

    /// Parses any canonical or legacy config string key losslessly into a [`ShaderProfile`].
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" => Some(Self::Off),
            "pure_4k_hdr" | "pure4k_hdr" | "pure4khdr" | "pure_4k" | "hdr" | "4k" => {
                Some(Self::Pure4kHdr)
            }
            "cinema_clarity" | "cinemaclarity" | "cas" => Some(Self::CinemaClarity),
            "anime_crisp" | "animecrisp" | "anime4k" | "anime4k_fast" | "anime4kfast" => {
                Some(Self::AnimeCrisp)
            }
            "fast_1080p" | "fast1080p" | "fast_cas" | "fast" => Some(Self::Fast1080p),
            _ => None,
        }
    }

    /// Whether this profile loads custom GLSL user shaders.
    pub fn uses_glsl_shaders(self) -> bool {
        !self.shader_filenames().is_empty()
    }
}

#[cfg(has_core)]
impl From<crate::core::config::ShaderProfile> for ShaderProfile {
    fn from(v: crate::core::config::ShaderProfile) -> Self {
        match v {
            crate::core::config::ShaderProfile::Off => Self::Off,
            crate::core::config::ShaderProfile::Pure4kHdr => Self::Pure4kHdr,
            crate::core::config::ShaderProfile::Cas => Self::CinemaClarity,
            crate::core::config::ShaderProfile::Anime4kFast => Self::AnimeCrisp,
            crate::core::config::ShaderProfile::Fast1080p => Self::Fast1080p,
        }
    }
}

#[cfg(has_core)]
impl From<ShaderProfile> for crate::core::config::ShaderProfile {
    fn from(v: ShaderProfile) -> Self {
        match v {
            ShaderProfile::Off => crate::core::config::ShaderProfile::Off,
            ShaderProfile::Pure4kHdr => crate::core::config::ShaderProfile::Pure4kHdr,
            ShaderProfile::CinemaClarity => crate::core::config::ShaderProfile::Cas,
            ShaderProfile::AnimeCrisp => crate::core::config::ShaderProfile::Anime4kFast,
            ShaderProfile::Fast1080p => crate::core::config::ShaderProfile::Fast1080p,
        }
    }
}

/// Recommends the optimal GPU shader profile based on content genre, resolution & HDR/DV state.
///
/// - Native 4K / UHD / HDR / Dolby Vision (including 4K HDR/DV animation & anime) -> [`ShaderProfile::Pure4kHdr`]
/// - SDR 1080p / 720p Anime / Animation -> [`ShaderProfile::AnimeCrisp`]
/// - Standard SDR 1080p / 720p live-action -> [`ShaderProfile::CinemaClarity`]
pub fn recommend_shader_profile(
    is_anime: bool,
    width: i64,
    height: i64,
    is_hdr: bool,
) -> ShaderProfile {
    if is_hdr || width >= 3000 || height >= 1600 {
        return ShaderProfile::Pure4kHdr;
    }
    if is_anime {
        return ShaderProfile::AnimeCrisp;
    }
    ShaderProfile::CinemaClarity
}

/// Variant of [`recommend_shader_profile`] with an explicit Dolby Vision (`is_dv`) flag.
pub fn recommend_shader_profile_with_dv(
    is_anime: bool,
    width: i64,
    height: i64,
    is_hdr: bool,
    is_dv: bool,
) -> ShaderProfile {
    recommend_shader_profile(is_anime, width, height, is_hdr || is_dv)
}

/// Paths of all bundled GLSL shaders materialized on disk.
#[derive(Debug, Clone)]
pub struct BundledShaderPaths {
    pub dir: PathBuf,
    pub cas_sharpen: PathBuf,
    pub cinema_clarity: PathBuf,
    pub anime_crisp: PathBuf,
}

/// Returns `%APPDATA%\aether-gpui\shaders` (with temp fallback if unavailable).
pub fn bundled_shader_dir() -> PathBuf {
    if let Some(roaming) = dirs::config_dir().or_else(|| std::env::var_os("APPDATA").map(PathBuf::from)) {
        return roaming.join("aether-gpui").join("shaders");
    }
    std::env::temp_dir().join("aether-gpui").join("shaders")
}

/// Returns `%APPDATA%\aether-gpui\shader-cache` for instant `vo=gpu-next` pipeline caching.
pub fn gpu_shader_cache_dir() -> PathBuf {
    if let Some(roaming) = dirs::config_dir().or_else(|| std::env::var_os("APPDATA").map(PathBuf::from)) {
        return roaming.join("aether-gpui").join("shader-cache");
    }
    std::env::temp_dir().join("aether-gpui").join("shader-cache")
}

fn materialize_shader_file(dir: &Path, filename: &str, content: &str) -> Result<PathBuf> {
    let path = dir.join(filename);
    let needs_write = match fs::read_to_string(&path) {
        Ok(existing) => existing != content,
        Err(_) => true,
    };
    if needs_write {
        fs::write(&path, content)
            .with_context(|| format!("failed to write bundled GLSL shader {}", path.display()))?;
    }
    Ok(path)
}

static BUNDLED_SHADERS_ONCE: OnceLock<BundledShaderPaths> = OnceLock::new();

/// Materializes all bundled MPV GLSL shaders into `%APPDATA%\aether-gpui\shaders\`
/// once per process (updating files only when missing or changed) and ensures the shader
/// cache directory exists.
pub fn ensure_bundled_shaders() -> Result<BundledShaderPaths> {
    if let Some(cached) = BUNDLED_SHADERS_ONCE.get() {
        return Ok(cached.clone());
    }

    let dir = bundled_shader_dir();
    fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create shader directory {}", dir.display()))?;
    let _ = fs::create_dir_all(gpu_shader_cache_dir());

    let cas_sharpen = materialize_shader_file(&dir, SHADER_CAS_SHARPEN_NAME, SHADER_CAS_SHARPEN_SRC)?;
    let cinema_clarity =
        materialize_shader_file(&dir, SHADER_CINEMA_CLARITY_NAME, SHADER_CINEMA_CLARITY_SRC)?;
    let anime_crisp = materialize_shader_file(&dir, SHADER_ANIME_CRISP_NAME, SHADER_ANIME_CRISP_SRC)?;

    let paths = BundledShaderPaths {
        dir,
        cas_sharpen,
        cinema_clarity,
        anime_crisp,
    };
    let _ = BUNDLED_SHADERS_ONCE.set(paths.clone());
    Ok(paths)
}

/// Returns the ordered materialized `.glsl` shader file paths for a [`ShaderProfile`].
///
/// Always ensures bundled shaders are written to `%APPDATA%\aether-gpui\shaders\` first.
pub fn discover_shader_files(profile: ShaderProfile) -> Vec<PathBuf> {
    if !profile.uses_glsl_shaders() {
        return Vec::new();
    }

    if let Ok(paths) = ensure_bundled_shaders() {
        return match profile {
            ShaderProfile::Off | ShaderProfile::Pure4kHdr => Vec::new(),
            ShaderProfile::CinemaClarity => vec![paths.cas_sharpen, paths.cinema_clarity],
            ShaderProfile::AnimeCrisp => vec![paths.anime_crisp, paths.cas_sharpen],
            ShaderProfile::Fast1080p => vec![paths.cas_sharpen],
        };
    }

    Vec::new()
}

/// Formats a list of shader paths for libmpv's `glsl-shaders` option/property.
///
/// Uses forward slashes (accepted natively on Windows without backslash-escape ambiguity)
/// and platform list separator (`;` on Windows, `:` on Unix).
pub fn format_mpv_shader_list(paths: &[PathBuf]) -> String {
    let sep = if cfg!(target_os = "windows") { ";" } else { ":" };
    paths
        .iter()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect::<Vec<_>>()
        .join(sep)
}

/// Extracts clean shader basenames (e.g. `["aether_cas_sharpen.glsl"]`) from
/// libmpv's raw `glsl-shaders` property string.
pub fn parse_active_shader_names(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let sep = if cfg!(target_os = "windows") { ';' } else { ':' };
    trimmed
        .split(sep)
        .filter_map(|entry| {
            let cleaned = entry.trim().trim_matches('"');
            if cleaned.is_empty() {
                return None;
            }
            Path::new(cleaned)
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_string)
                .or_else(|| Some(cleaned.to_string()))
        })
        .collect()
}

/// Result describing which GLSL shaders and scaling settings were applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShaderApplyResult {
    pub profile: ShaderProfile,
    pub used_glsl_files: Vec<PathBuf>,
    pub used_builtin_fallback: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_shaders_materialize_to_appdata_with_valid_mpv_hooks() {
        let paths = ensure_bundled_shaders().expect("materialize bundled shaders");
        assert!(paths.cas_sharpen.is_file());
        assert!(paths.cinema_clarity.is_file());
        assert!(paths.anime_crisp.is_file());

        for (label, path) in [
            ("cas", &paths.cas_sharpen),
            ("clarity", &paths.cinema_clarity),
            ("anime", &paths.anime_crisp),
        ] {
            let src = fs::read_to_string(path).expect("read materialized shader");
            assert!(
                src.contains("//!HOOK OUTPUT")
                    && !src.contains("//!HOOK MAIN")
                    && src.contains("//!BIND HOOKED")
                    && src.contains("vec4 hook()"),
                "{label} shader must use post-tone-mapping //!HOOK OUTPUT directive"
            );
        }

        assert!(discover_shader_files(ShaderProfile::Off).is_empty());
        assert!(discover_shader_files(ShaderProfile::Pure4kHdr).is_empty());
        assert_eq!(discover_shader_files(ShaderProfile::CinemaClarity).len(), 2);
        assert_eq!(discover_shader_files(ShaderProfile::AnimeCrisp).len(), 2);
        assert_eq!(discover_shader_files(ShaderProfile::Fast1080p).len(), 1);
    }

    #[test]
    fn shader_list_formatting_and_name_parsing_roundtrip() {
        let files = discover_shader_files(ShaderProfile::CinemaClarity);
        let formatted = format_mpv_shader_list(&files);
        assert!(!formatted.contains('\\'), "shader list must normalize slashes");
        let parsed = parse_active_shader_names(Some(&formatted));
        assert_eq!(
            parsed,
            vec![
                SHADER_CAS_SHARPEN_NAME.to_string(),
                SHADER_CINEMA_CLARITY_NAME.to_string(),
            ]
        );
    }

    #[test]
    fn recommend_shader_profile_gates_hdr_dv_and_4k_ahead_of_anime() {
        // 4K HDR / DV animation or anime MUST select Pure4kHdr (never AnimeCrisp!)
        assert_eq!(
            recommend_shader_profile(true, 3840, 2160, true),
            ShaderProfile::Pure4kHdr
        );
        assert_eq!(
            recommend_shader_profile(true, 3840, 2160, false),
            ShaderProfile::Pure4kHdr
        );
        assert_eq!(
            recommend_shader_profile(true, 1920, 1080, true),
            ShaderProfile::Pure4kHdr
        );
        assert_eq!(
            recommend_shader_profile_with_dv(true, 1920, 1080, false, true),
            ShaderProfile::Pure4kHdr
        );

        // SDR 1080p animation / anime selects AnimeCrisp
        assert_eq!(
            recommend_shader_profile(true, 1920, 1080, false),
            ShaderProfile::AnimeCrisp
        );
        // SDR 1080p live-action selects CinemaClarity
        assert_eq!(
            recommend_shader_profile(false, 1920, 1080, false),
            ShaderProfile::CinemaClarity
        );
    }

    #[test]
    fn shader_profile_config_keys_and_core_conversion_roundtrip_losslessly() {
        for &profile in ShaderProfile::all() {
            let key = profile.as_config_key();
            assert_eq!(
                ShaderProfile::from_config_key(key),
                Some(profile),
                "lossless config key roundtrip failed for {profile:?}"
            );
            #[cfg(has_core)]
            {
                let core_prof: crate::core::config::ShaderProfile = profile.into();
                let back: ShaderProfile = core_prof.into();
                assert_eq!(
                    back, profile,
                    "lossless core::config::ShaderProfile roundtrip failed for {profile:?}"
                );
            }
        }

        // Legacy key compatibility
        assert_eq!(ShaderProfile::from_config_key("off"), Some(ShaderProfile::Off));
        assert_eq!(
            ShaderProfile::from_config_key("pure_4k_hdr"),
            Some(ShaderProfile::Pure4kHdr)
        );
        assert_eq!(
            ShaderProfile::from_config_key("cas"),
            Some(ShaderProfile::CinemaClarity)
        );
        assert_eq!(
            ShaderProfile::from_config_key("anime4k_fast"),
            Some(ShaderProfile::AnimeCrisp)
        );
        assert_eq!(
            ShaderProfile::from_config_key("fast_1080p"),
            Some(ShaderProfile::Fast1080p)
        );
        assert_eq!(ShaderProfile::from_config_key("unknown_profile"), None);
    }
}
