//! Per-session display colors; no broker writes, packet mutation or persistence.
use janus_services::Direction;
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet, hash_map::RandomState},
    hash::BuildHasher,
};

/// Colors are chosen as text accents: darker in light mode and brighter in dark mode.
pub(super) const SWATCHES: [(u32, u32); 10] = [
    (0x1b5ac4, 0x8badff),
    (0x006d67, 0x58d7c9),
    (0x28702c, 0x96d575),
    (0x866005, 0xf1c65a),
    (0xa0410d, 0xffa578),
    (0xac2e46, 0xff93a3),
    (0x9a338e, 0xf3a0e5),
    (0x6639ab, 0xc7a7ff),
    (0x405292, 0xa5b7f4),
    (0x25677f, 0x8dd4ef),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    Swatch(usize),
    Custom(u32),
}

impl Choice {
    pub(super) fn rgb(self, dark: bool) -> Option<u32> {
        match self {
            Self::Swatch(index) => SWATCHES
                .get(index)
                .map(|&(light, night)| if dark { night } else { light }),
            Self::Custom(rgb) if rgb <= 0xff_ffff => Some(rgb),
            Self::Custom(_) => None,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct SubscriptionColors {
    choices: HashMap<String, Choice>,
    // Sorted only when active filters change, not for each incoming message.
    patterns: Vec<String>,
    hasher: RandomState,
    ordinal: u64,
}

impl SubscriptionColors {
    pub(super) fn sync(&mut self, confirmed: &[String]) {
        let known: HashSet<_> = confirmed.iter().map(String::as_str).collect();
        let count = self.choices.len();
        self.choices
            .retain(|filter, _| known.contains(filter.as_str()));
        let mut changed = count != self.choices.len();
        for name in confirmed {
            if self.choices.contains_key(name) {
                continue;
            }
            let choice = self.next_choice();
            self.choices.insert(name.clone(), choice);
            changed = true;
        }
        if changed {
            self.patterns = self
                .choices
                .keys()
                .filter(|name| {
                    name.contains(['+', '#']) || super::shared_topic_pattern(name).is_some()
                })
                .cloned()
                .collect();
            self.patterns.sort_by(|a, b| {
                specificity(b)
                    .cmp(&specificity(a))
                    .then_with(|| a.starts_with("$share/").cmp(&b.starts_with("$share/")))
                    .then_with(|| a.cmp(b))
            });
        }
    }

    pub(super) fn next_choice(&mut self) -> Choice {
        // Track palette availability, not message count. A manual color may
        // intentionally equal a preset without reserving it.
        let mut used = [false; SWATCHES.len()];
        for choice in self.choices.values() {
            if let Choice::Swatch(index) = choice {
                used[*index] = true;
            }
        }
        let unused: Vec<_> = (0..SWATCHES.len()).filter(|&index| !used[index]).collect();
        let bits = self.hasher.hash_one(self.ordinal);
        self.ordinal = self.ordinal.wrapping_add(1);
        Choice::Swatch(if unused.is_empty() {
            (bits % SWATCHES.len() as u64) as usize
        } else {
            unused[(bits % unused.len() as u64) as usize]
        })
    }

    pub(super) fn choice(&self, filter: &str) -> Option<Choice> {
        self.choices.get(filter).copied()
    }

    pub(super) fn set(&mut self, filter: &str, choice: Choice) -> bool {
        if choice.rgb(false).is_none() {
            return false;
        }
        let Some(existing) = self.choices.get_mut(filter) else {
            return false;
        };
        *existing = choice;
        true
    }

    pub(super) fn color(&self, filter: &str, dark: bool) -> Option<u32> {
        self.choice(filter)?.rgb(dark)
    }

    pub(super) fn topic_color(&self, topic: &str, direction: Direction, dark: bool) -> Option<u32> {
        if direction != Direction::Rx {
            return None;
        }
        if !topic.starts_with("$share/")
            && let Some(color) = self.color(topic, dark)
        {
            return Some(color);
        }
        let filter = self
            .patterns
            .iter()
            .find(|name| super::filter_matches_topic(name, topic))?;
        self.color(filter, dark)
    }
}

// More literal levels, then a bounded filter, then more constrained depth.
// Do not count the shared prefix or group as additional literal levels.
// Equal scores prefer ordinary filters, then use the full key as a stable tie-break.
fn specificity(filter: &str) -> (usize, bool, usize, Reverse<usize>) {
    let filter = super::shared_topic_pattern(filter).unwrap_or(filter);
    let mut literals = 0;
    let mut singles = 0;
    let mut bounded = true;
    for level in filter.split('/') {
        match level {
            "#" => bounded = false,
            "+" => singles += 1,
            _ => literals += 1,
        }
    }
    (literals, bounded, literals + singles, Reverse(singles))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_colors_keep_distinct_groups_and_use_inner_specificity() {
        let exact_a = "$share/alpha/plant/1/temp";
        let exact_z = "$share/zulu/plant/1/temp";
        let wildcard = "$share/group-with-a-long-name/plant/+/temp";
        let ordinary = "plant/1/temp";
        let system = "$share/alpha/$SYS/#";
        let match_all = "$share/alpha/#";
        let names = |filters: &[&str]| filters.iter().map(|key| (*key).into()).collect::<Vec<_>>();
        let mut colors = SubscriptionColors::default();
        colors.sync(&names(&[
            wildcard, exact_z, exact_a, ordinary, system, match_all,
        ]));
        for (filter, color) in [
            (ordinary, 1),
            (exact_a, 2),
            (exact_z, 3),
            (wildcard, 4),
            (system, 5),
        ] {
            assert!(colors.set(filter, Choice::Custom(color)));
        }
        assert_eq!(colors.topic_color(ordinary, Direction::Rx, false), Some(1));
        colors.sync(&names(&[wildcard, exact_z, exact_a, system, match_all]));
        assert_eq!(colors.topic_color(ordinary, Direction::Rx, false), Some(2));
        colors.sync(&names(&[wildcard, exact_z, system, match_all]));
        assert!(colors.choice(exact_a).is_none());
        assert_eq!(colors.topic_color(ordinary, Direction::Rx, false), Some(3));
        assert_eq!(
            colors.topic_color("plant/9/temp", Direction::Rx, false),
            Some(4)
        );
        assert_eq!(
            colors.topic_color("$SYS/status", Direction::Rx, false),
            Some(5)
        );
        assert_eq!(
            colors.topic_color("$OTHER/status", Direction::Rx, false),
            None
        );
        assert_eq!(colors.topic_color(ordinary, Direction::Tx, false), None);
    }

    #[test]
    fn random_first_cycle_unique_stable_and_reuses_after_exhaustion() {
        let mut colors = SubscriptionColors::default();
        let mut names: Vec<_> = (0..SWATCHES.len()).map(|i| format!("device/{i}")).collect();
        colors.sync(&names);
        let first: HashSet<_> = names
            .iter()
            .map(|f| colors.color(f, false).unwrap())
            .collect();
        assert_eq!(first.len(), SWATCHES.len());
        let chosen = colors.choice("device/0").unwrap();
        names.reverse();
        names.push("other".into());
        colors.sync(&names);
        assert_eq!(colors.choice("device/0"), Some(chosen));
        assert!(first.contains(&colors.color("other", false).unwrap()));
        assert_ne!(
            colors.color("device/0", false),
            colors.color("device/0", true)
        );
    }

    #[test]
    fn topic_prefers_exact_then_narrower_filter_and_keeps_system_scope() {
        let mut colors = SubscriptionColors::default();
        let mut active = ["#", "sensor/#", "sensor/+", "sensor/one", "$SYS/#"]
            .map(str::to_owned)
            .to_vec();
        colors.sync(&active);
        for (i, filter) in active.iter().enumerate() {
            assert!(colors.set(filter, Choice::Custom(i as u32 + 1)));
        }
        assert_eq!(
            colors.topic_color("sensor/one", Direction::Rx, false),
            Some(4)
        );
        assert_eq!(
            colors.topic_color("sensor/two", Direction::Rx, true),
            Some(3)
        );
        assert_eq!(
            colors.topic_color("sensor/two/data", Direction::Rx, false),
            Some(2)
        );
        assert_eq!(colors.topic_color("sensor", Direction::Rx, false), Some(2));
        assert_eq!(colors.topic_color("sensor/", Direction::Rx, false), Some(3));
        assert_eq!(
            colors.topic_color("$SYS/state", Direction::Rx, false),
            Some(5)
        );
        assert_eq!(
            colors.topic_color("$OTHER/state", Direction::Rx, false),
            None
        );
        assert_eq!(colors.topic_color("sensor/one", Direction::Tx, false), None);
        active.retain(|f| f != "sensor/one");
        colors.sync(&active);
        assert_eq!(
            colors.topic_color("sensor/one", Direction::Rx, false),
            Some(3)
        );
        assert_eq!(colors.choice("sensor/one"), None);
        assert!(!colors.set("sensor/+", Choice::Custom(0x1_000000)));
    }

    #[test]
    fn incomparable_overlap_has_deterministic_tiebreak_independent_of_order() {
        let mut colors = SubscriptionColors::default();
        let mut names = ["x/+", "+/x"].map(str::to_owned);
        colors.sync(&names);
        assert!(colors.set("x/+", Choice::Custom(0x111111)));
        assert!(colors.set("+/x", Choice::Custom(0x222222)));
        assert_eq!(
            colors.topic_color("x/x", Direction::Rx, true),
            Some(0x222222)
        );
        names.reverse();
        colors.sync(&names);
        assert_eq!(
            colors.topic_color("x/x", Direction::Rx, true),
            Some(0x222222)
        );
    }
}
