pub mod ai_subtitles;
pub mod calendar;
pub mod config;
pub mod downloads;
pub mod library;
pub mod local_ai;
pub mod runtime_bootstrap;
pub mod stream_ranker;
pub mod subtitles;
pub mod taste;
pub mod translate;
pub mod updater;
pub mod win_integration;

pub use translate::{
    get_cached_turkish, get_cached_turkish_map, is_likely_turkish, prewarm_turkish_batch,
    translate_batch_to_turkish, translate_to_turkish,
};
