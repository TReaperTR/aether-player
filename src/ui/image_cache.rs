//! Bounded LRU GPU Image Cache for AetherPlayer GPUI.
//!
//! Replaces GPUI's unbounded `RetainAllImageCache` so browsing large libraries and
//! Discover catalogs never leaks Direct3D 11 sprite atlas VRAM. When resident entries
//! exceed `capacity`, the least-recently-used **resolved** entry is evicted and its GPU
//! texture is released via `cx.drop_image(image, Some(window))`. In-flight `Loading`
//! futures are preserved whenever possible.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use gpui::{
    hash, App, AppContext, Entity, ImageCache, ImageCacheError, ImageCacheItem, RenderImage,
    Resource, Window,
};

/// Default upper bound for resident poster/backdrop textures in GPU sprite atlas memory.
pub const DEFAULT_MAX_IMAGES: usize = 260;

struct LruEntry<V> {
    value: V,
    last_used: u64,
}

/// Pure, runtime-agnostic bounded LRU map with resolved-first eviction semantics.
struct LruCore<V> {
    entries: HashMap<u64, LruEntry<V>>,
    max_entries: usize,
    clock: u64,
    evicted_count: u64,
}

impl<V> LruCore<V> {
    fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(1);
        Self {
            entries: HashMap::with_capacity(cap.min(1024)),
            max_entries: cap,
            clock: 0,
            evicted_count: 0,
        }
    }

    #[inline]
    fn next_tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    #[inline]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    fn capacity(&self) -> usize {
        self.max_entries
    }

    #[inline]
    fn evicted_count(&self) -> u64 {
        self.evicted_count
    }

    /// Touches `key` if present and returns a shared reference to its value.
    fn get_and_touch(&mut self, key: u64) -> Option<&V> {
        if let Some(entry) = self.entries.get_mut(&key) {
            self.clock = self.clock.wrapping_add(1);
            entry.last_used = self.clock;
            Some(&entry.value)
        } else {
            None
        }
    }

    /// Inserts `value` under `key` and returns any replaced/evicted entries.
    ///
    /// While `len() > max_entries`, evicts the least-recently-used **resolved** entry
    /// (excluding the newly inserted `key` and preferring not to cancel in-flight
    /// loads). As a hard memory safety valve, if no resolved entry exists and total
    /// entries exceed `2 * max_entries`, the oldest in-flight entry is evicted.
    fn insert_and_evict<F>(&mut self, key: u64, value: V, is_resolved: F) -> Vec<V>
    where
        F: Fn(&V) -> bool,
    {
        let mut evicted = Vec::new();
        let tick = self.next_tick();
        if let Some(prev) = self.entries.insert(
            key,
            LruEntry {
                value,
                last_used: tick,
            },
        ) {
            evicted.push(prev.value);
        }

        let hard_cap = self.max_entries.saturating_mul(2);
        while self.entries.len() > self.max_entries {
            let lru_resolved_key = self
                .entries
                .iter()
                .filter(|&(&k, e)| k != key && is_resolved(&e.value))
                .min_by_key(|&(_, e)| e.last_used)
                .map(|(&k, _)| k);

            let victim_key = if let Some(k) = lru_resolved_key {
                Some(k)
            } else if self.entries.len() > hard_cap {
                self.entries
                    .iter()
                    .filter(|&(&k, _)| k != key)
                    .min_by_key(|&(_, e)| e.last_used)
                    .map(|(&k, _)| k)
            } else {
                None
            };

            let Some(victim_key) = victim_key else {
                break;
            };
            if let Some(removed) = self.entries.remove(&victim_key) {
                self.evicted_count = self.evicted_count.saturating_add(1);
                evicted.push(removed.value);
            } else {
                break;
            }
        }

        evicted
    }

    fn remove(&mut self, key: u64) -> Option<V> {
        self.entries.remove(&key).map(|e| e.value)
    }

    fn drain_all(&mut self) -> Vec<V> {
        self.entries.drain().map(|(_, e)| e.value).collect()
    }
}

/// Bounded LRU [`gpui::ImageCache`] that caps resident GPU textures at `max_entries`
/// (default [`DEFAULT_MAX_IMAGES`] = 260) and frees evicted textures from GPUI's atlas.
pub struct BoundedLruImageCache {
    core: LruCore<ImageCacheItem>,
}

impl fmt::Debug for BoundedLruImageCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoundedLruImageCache")
            .field("len", &self.core.len())
            .field("capacity", &self.core.capacity())
            .field("evicted_count", &self.core.evicted_count())
            .finish()
    }
}

impl BoundedLruImageCache {
    /// Creates a new bounded LRU image cache entity with capacity `max_entries` (min 1).
    ///
    /// Registers an `observe_release` hook so all resident GPU textures are released
    /// cleanly when the cache entity is dropped.
    pub fn new(max_entries: usize, cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|_cx| Self {
            core: LruCore::new(max_entries),
        });
        cx.observe_release(&entity, |cache, cx| {
            for item in cache.core.drain_all() {
                if let Some(Ok(image)) = item.get() {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        entity
    }

    /// Creates a new bounded LRU image cache using [`DEFAULT_MAX_IMAGES`] (260).
    pub fn with_default_capacity(cx: &mut App) -> Entity<Self> {
        Self::new(DEFAULT_MAX_IMAGES, cx)
    }

    /// Loads or retrieves a cached image for `source`, bumping its LRU recency and
    /// evicting the least-recently-used resolved entry when over capacity.
    pub fn load(
        &mut self,
        source: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = hash(source);

        if let Some(item) = self.core.get_and_touch(key) {
            return item.use_image(window);
        }

        let item = ImageCacheItem::new(source, cx);
        let result = item.use_image(window);
        let evicted = self
            .core
            .insert_and_evict(key, item, |entry| entry.get().is_some());

        for old_item in evicted {
            if let Some(Ok(image)) = old_item.get() {
                cx.drop_image(image, Some(window));
            }
        }

        result
    }

    /// Removes all entries from the cache and frees every resident GPU texture.
    pub fn clear_all(&mut self, window: &mut Window, cx: &mut App) {
        for item in self.core.drain_all() {
            if let Some(Ok(image)) = item.get() {
                cx.drop_image(image, Some(window));
            }
        }
    }

    /// Alias for [`Self::clear_all`] matching `RetainAllImageCache::clear`.
    pub fn clear(&mut self, window: &mut Window, cx: &mut App) {
        self.clear_all(window, cx);
    }

    /// Removes a single resource from the cache and releases its GPU texture if loaded.
    pub fn remove(&mut self, source: &Resource, window: &mut Window, cx: &mut App) {
        let key = hash(source);
        if let Some(item) = self.core.remove(key) {
            if let Some(Ok(image)) = item.get() {
                cx.drop_image(image, Some(window));
            }
        }
    }

    /// Number of entries currently tracked in the cache (resolved + in-flight).
    pub fn len(&self) -> usize {
        self.core.len()
    }

    /// Returns `true` if no entries are cached.
    pub fn is_empty(&self) -> bool {
        self.core.is_empty()
    }

    /// Maximum target number of resident image entries before LRU eviction triggers.
    pub fn capacity(&self) -> usize {
        self.core.capacity()
    }

    /// Cumulative count of LRU-evicted entries since creation.
    pub fn evicted_count(&self) -> u64 {
        self.core.evicted_count()
    }
}

impl ImageCache for BoundedLruImageCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        BoundedLruImageCache::load(self, resource, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct MockItem {
        id: u64,
        resolved: bool,
    }

    impl MockItem {
        fn resolved(id: u64) -> Self {
            Self { id, resolved: true }
        }

        fn loading(id: u64) -> Self {
            Self {
                id,
                resolved: false,
            }
        }
    }

    #[test]
    fn default_capacity_is_260_and_zero_clamps_to_one() {
        assert_eq!(DEFAULT_MAX_IMAGES, 260);
        let core = LruCore::<MockItem>::new(0);
        assert_eq!(core.capacity(), 1);
        assert!(core.is_empty());
    }

    #[test]
    fn lru_evicts_least_recently_used_resolved_entry_and_respects_touch() {
        let mut core = LruCore::new(3);

        assert!(core
            .insert_and_evict(1, MockItem::resolved(1), |v| v.resolved)
            .is_empty());
        assert!(core
            .insert_and_evict(2, MockItem::resolved(2), |v| v.resolved)
            .is_empty());
        assert!(core
            .insert_and_evict(3, MockItem::resolved(3), |v| v.resolved)
            .is_empty());
        assert_eq!(core.len(), 3);
        assert_eq!(core.evicted_count(), 0);

        // Touch key 1 so key 2 becomes the least-recently-used entry.
        assert_eq!(core.get_and_touch(1).map(|v| v.id), Some(1));

        let evicted = core.insert_and_evict(4, MockItem::resolved(4), |v| v.resolved);
        assert_eq!(evicted, vec![MockItem::resolved(2)]);
        assert_eq!(core.len(), 3);
        assert_eq!(core.evicted_count(), 1);
        assert!(core.get_and_touch(2).is_none());
        assert!(core.get_and_touch(1).is_some());
        assert!(core.get_and_touch(3).is_some());
        assert!(core.get_and_touch(4).is_some());

        // Touching 1, 3, 4 in order leaves 1 as the oldest among {1, 3, 4}.
        let evicted2 = core.insert_and_evict(5, MockItem::resolved(5), |v| v.resolved);
        assert_eq!(evicted2, vec![MockItem::resolved(1)]);
        assert_eq!(core.len(), 3);
        assert_eq!(core.evicted_count(), 2);
    }

    #[test]
    fn eviction_prefers_resolved_entries_over_in_flight_loads() {
        let mut core = LruCore::new(3);

        // Oldest entry (1) is still loading; entry (2) is resolved; entry (3) is loading.
        core.insert_and_evict(1, MockItem::loading(1), |v| v.resolved);
        core.insert_and_evict(2, MockItem::resolved(2), |v| v.resolved);
        core.insert_and_evict(3, MockItem::loading(3), |v| v.resolved);

        // Inserting (4) must evict resolved (2) rather than older in-flight (1).
        let evicted = core.insert_and_evict(4, MockItem::loading(4), |v| v.resolved);
        assert_eq!(evicted, vec![MockItem::resolved(2)]);
        assert_eq!(core.len(), 3);
        assert_eq!(core.evicted_count(), 1);
        assert!(core.get_and_touch(1).is_some());
        assert!(core.get_and_touch(2).is_none());

        // Now all entries {1, 3, 4} are in-flight; inserting (5) should NOT cancel any in-flight load.
        let evicted_none = core.insert_and_evict(5, MockItem::loading(5), |v| v.resolved);
        assert!(evicted_none.is_empty());
        assert_eq!(core.len(), 4);
        assert_eq!(core.evicted_count(), 1);
    }

    #[test]
    fn bounded_capacity_260_caps_resident_count_and_counts_evictions() {
        let mut core = LruCore::new(DEFAULT_MAX_IMAGES);
        for id in 0..400u64 {
            core.insert_and_evict(id, MockItem::resolved(id), |v| v.resolved);
        }
        assert_eq!(core.len(), DEFAULT_MAX_IMAGES);
        assert_eq!(core.evicted_count(), 400 - DEFAULT_MAX_IMAGES as u64);
        assert!(core.get_and_touch(0).is_none());
        assert!(core.get_and_touch(139).is_none());
        assert!(core.get_and_touch(140).is_some());
        assert!(core.get_and_touch(399).is_some());

        let drained = core.drain_all();
        assert_eq!(drained.len(), DEFAULT_MAX_IMAGES);
        assert!(core.is_empty());
    }
}
