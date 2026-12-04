//! The Installed list's order: the index math the page's drag and its keys share, and the saving of a move.
//!
//! The builder owns the load order (`mod order <id> --up|--down` moves one mod one place among the mods) and has no
//! command that sets a place outright, so a move from place `from` to place `to` is `|to - from|` one-place steps of the
//! same mod. Only the player's own mods are ordered: the built-in ones load first and keep their place.
use super::{
    Screen, Section,
    builder::{args, field},
    view::{has_code, loads_last},
};
use crate::players;
use anyhow::{Result, bail};
use std::path::Path;

/// One step of the builder's `order` command: a place earlier (`--up`) or later (`--down`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Up,
    Down,
}

impl Step {
    pub(super) fn flag(self) -> &'static str {
        match self {
            Self::Up => "--up",
            Self::Down => "--down",
        }
    }

    fn back(self) -> Self {
        match self {
            Self::Up => Self::Down,
            Self::Down => Self::Up,
        }
    }
}

/// The place a row dragged to `top` (its top edge, in the list's own coordinates) lands on: the place whose row it
/// covers most, kept inside the list.
pub(super) fn target(top: f32, stride: f32, count: usize) -> usize {
    if count == 0 || stride <= 0.0 || !top.is_finite() {
        return 0;
    }
    let place = (top / stride).round().max(0.0) as usize;
    place.min(count - 1)
}

/// The place row `row` shows while row `from` is held over place `to`: the rows between slide one place out of its way.
pub(super) fn slot(row: usize, from: usize, to: usize) -> usize {
    if row == from {
        to
    } else if from < row && row <= to {
        row - 1
    } else if to <= row && row < from {
        row + 1
    } else {
        row
    }
}

/// The one-place steps that take a mod from `from` to `to`.
pub(super) fn steps(from: usize, to: usize) -> impl Iterator<Item = Step> {
    let (step, count) = if to < from {
        (Step::Up, from - to)
    } else {
        (Step::Down, to - from)
    };
    std::iter::repeat_n(step, count)
}

/// Move the item at `from` to place `to`, the others closing up and opening as the page shows them.
pub(super) fn moved<T>(items: &mut Vec<T>, from: usize, to: usize) -> bool {
    if from == to || from >= items.len() || to >= items.len() {
        return false;
    }
    let item = items.remove(from);
    items.insert(to, item);
    true
}

/// A move the builder refused part of the way, and whether the steps already made were taken back.
#[derive(Debug)]
pub(super) struct Failed<E> {
    pub(super) error: E,
    pub(super) restored: bool,
}

/// Save a move one step at a time with `apply`. A refusal takes back the steps already made (the way they came), so the
/// builder's order is the one the player started from; `restored` says whether that worked too.
pub(super) fn save<E>(
    from: usize,
    to: usize,
    mut apply: impl FnMut(Step) -> Result<(), E>,
) -> Result<(), Failed<E>> {
    let mut done = Vec::new();
    for step in steps(from, to) {
        if let Err(error) = apply(step) {
            let restored = done
                .iter()
                .rev()
                .all(|made: &Step| apply(made.back()).is_ok());
            return Err(Failed { error, restored });
        }
        done.push(step);
    }
    Ok(())
}

impl Screen {
    /// A mod dragged (or moved with the keys) from place `from` to place `to` among the player's own mods: the rows
    /// change at once, so the list shows what the player did while the builder saves it. Returns the mod's id, or
    /// nothing when this move is not one the page can make.
    pub(super) fn begin_reorder(&mut self, from: usize, to: usize) -> Option<String> {
        let own = self.rows.iter().take_while(|r| r["system"] != true).count();
        let row = self.rows.get(from)?;
        if self.section != Section::Installed
            || self.basic
            || self.review.is_some()
            || from >= own
            || to >= own
            || row["loose"] == true
            // (nothing passes between the mods that load last and the others)
            || self.rows.get(to).is_some_and(|other| loads_last(other) != loads_last(row))
        {
            return None;
        }
        let id = field(row, "id").to_owned();
        if id.is_empty() || !moved(&mut self.rows, from, to) {
            return None;
        }
        self.selection = to;
        Some(id)
    }

    /// Save the move `begin_reorder` showed. A failure puts the builder's order back, reads it and says so on the page.
    pub(super) fn save_order(
        &mut self,
        root: &Path,
        id: &str,
        from: usize,
        to: usize,
    ) -> Result<()> {
        let code = self.rows.get(to).is_some_and(has_code);
        let idle = if self.while_playing(&args(&["order", id])) {
            Ok(())
        } else {
            players::ensure_idle()
        };
        let saved = match idle {
            Ok(()) => save(from, to, |step| {
                self.run(root, &args(&["order", id, step.flag()]))
                    .map(|_| ())
            }),
            Err(error) => Err(Failed {
                error,
                restored: true,
            }),
        };
        // (what the builder holds now is what the page shows, whatever happened)
        if let Err(error) = self.load(root, Section::Installed) {
            if saved.is_err() {
                moved(&mut self.rows, to, from);
                self.selection = from;
            }
            return Err(error);
        }
        let place = self.rows.iter().position(|r| field(r, "id") == id);
        if let Some(place) = place {
            self.select(place);
        }
        match saved {
            Ok(()) if place == Some(to) => {
                self.code_changed |= code;
                Ok(())
            }
            Ok(()) => bail!(
                "{}",
                self.words.t(
                    "The new order could not be saved. The list shows the order the builder has now."
                )
            ),
            Err(failed) => {
                let summary = self.words.t(if failed.restored {
                    "The new order could not be saved, so the previous order is back."
                } else {
                    "The new order could not be saved. The list shows the order the builder has now."
                });
                bail!("{summary}\n{}", self.say(&failed.error))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{cell::RefCell, rc::Rc};

    fn ids(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_drag_lands_on_the_place_it_covers_most() {
        // (rows 74 tall with 10 between: a stride of 84)
        assert_eq!(target(0.0, 84.0, 5), 0);
        assert_eq!(target(41.0, 84.0, 5), 0);
        assert_eq!(target(43.0, 84.0, 5), 1);
        assert_eq!(target(3.0 * 84.0 + 10.0, 84.0, 5), 3);
        // (dragged above the list or below it, it stays on the first and the last place)
        assert_eq!(target(-300.0, 84.0, 5), 0);
        assert_eq!(target(9000.0, 84.0, 5), 4);
        assert_eq!(target(f32::NAN, 84.0, 5), 0);
        assert_eq!(target(100.0, 0.0, 5), 0);
        assert_eq!(target(100.0, 84.0, 0), 0);
    }

    #[test]
    fn the_rows_between_slide_one_place_out_of_the_way() {
        // (row 1 held over place 3: rows 2 and 3 move up)
        let shown: Vec<_> = (0..5).map(|row| slot(row, 1, 3)).collect();
        assert_eq!(shown, [0, 3, 1, 2, 4]);
        // (row 3 held over place 1: rows 1 and 2 move down)
        let shown: Vec<_> = (0..5).map(|row| slot(row, 3, 1)).collect();
        assert_eq!(shown, [0, 2, 3, 1, 4]);
        // (held over its own place nothing moves, and every place is used once)
        assert!((0..5).all(|row| slot(row, 2, 2) == row));
        for (from, to) in [(0, 4), (4, 0), (2, 3), (3, 2)] {
            let mut places: Vec<_> = (0..5).map(|row| slot(row, from, to)).collect();
            places.sort_unstable();
            assert_eq!(places, [0, 1, 2, 3, 4]);
        }
    }

    #[test]
    fn up_and_down_are_one_place_steps() {
        assert_eq!(steps(3, 1).collect::<Vec<_>>(), [Step::Up, Step::Up]);
        assert_eq!(steps(0, 3).collect::<Vec<_>>(), [Step::Down; 3]);
        assert_eq!(steps(2, 2).count(), 0);
        assert_eq!((Step::Up.flag(), Step::Down.flag()), ("--up", "--down"));
    }

    #[test]
    fn the_shown_slots_are_the_order_after_the_drop() {
        let mut list = ids(&["a", "b", "c", "d"]);
        let shown: Vec<_> = (0..4).map(|row| slot(row, 1, 3)).collect();
        assert!(moved(&mut list, 1, 3));
        assert_eq!(list, ids(&["a", "c", "d", "b"]));
        let after: Vec<_> = ["a", "b", "c", "d"]
            .iter()
            .map(|id| list.iter().position(|l| l == id).unwrap())
            .collect();
        assert_eq!(shown, after);
        // (a cancel changes nothing: the held row over its own place, or a move off the list)
        let mut same = ids(&["a", "b"]);
        assert!(!moved(&mut same, 1, 1));
        assert!(!moved(&mut same, 0, 2));
        assert!(!moved(&mut same, 2, 0));
        assert_eq!(same, ids(&["a", "b"]));
    }

    /// A builder with its own list: it swaps the mod with its neighbour, and refuses its n-th call when asked.
    fn builder(
        list: &Rc<RefCell<Vec<&'static str>>>,
        id: &'static str,
        refuse: Option<usize>,
    ) -> (impl FnMut(Step) -> Result<(), String>, Rc<RefCell<usize>>) {
        let (list, calls) = (Rc::clone(list), Rc::new(RefCell::new(0)));
        let counted = Rc::clone(&calls);
        let step = move |step| {
            *counted.borrow_mut() += 1;
            if Some(*counted.borrow()) == refuse {
                return Err("busy".to_owned());
            }
            let mut list = list.borrow_mut();
            let at = list.iter().position(|l| *l == id).unwrap();
            let to = if step == Step::Up { at - 1 } else { at + 1 };
            list.swap(at, to);
            Ok(())
        };
        (step, calls)
    }

    #[test]
    fn a_saved_move_leaves_the_builder_in_the_new_order() {
        let list = Rc::new(RefCell::new(vec!["a", "b", "c", "d"]));
        let (step, calls) = builder(&list, "a", None);
        assert!(save(0, 2, step).is_ok());
        assert_eq!(*list.borrow(), ["b", "c", "a", "d"]);
        assert_eq!(*calls.borrow(), 2);
    }

    #[test]
    fn a_refused_step_takes_back_the_steps_before_it() {
        let list = Rc::new(RefCell::new(vec!["a", "b", "c", "d"]));
        // (the third call is refused: two steps were made, then taken back)
        let (step, calls) = builder(&list, "d", Some(3));
        let failed = save(3, 0, step).unwrap_err();
        assert_eq!(failed.error, "busy");
        assert!(failed.restored);
        assert_eq!(*list.borrow(), ["a", "b", "c", "d"]);
        assert_eq!(*calls.borrow(), 5);
        // (a first step refused has nothing to take back)
        let (step, calls) = builder(&list, "d", Some(1));
        let failed = save(3, 1, step).unwrap_err();
        assert!(failed.restored);
        assert_eq!(*calls.borrow(), 1);
        // (steps that cannot be taken back say so)
        let mut tries = 0;
        let failed = save(0, 2, |_| {
            tries += 1;
            if tries == 1 { Ok(()) } else { Err("refused") }
        })
        .unwrap_err();
        assert!(!failed.restored);
    }

    fn page(ids: &[(&str, bool)]) -> Screen {
        Screen {
            section: Section::Installed,
            rows: ids
                .iter()
                .map(|(id, system)| json!({"id": id, "system": system}))
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn no_move_passes_a_mod_that_loads_last() {
        let mut s = page(&[("a", false), ("b", false), ("rando", false)]);
        s.rows[2]["manifest"] = json!({"order": "last"});
        assert!(s.begin_reorder(2, 0).is_none());
        assert!(s.begin_reorder(0, 2).is_none());
        assert_eq!(s.begin_reorder(0, 1).as_deref(), Some("a"));
        // (the side card's Earlier and Later: not offered across the line either)
        s.selection = 1;
        assert!(s.can_move(Some(0)) && !s.can_move(Some(2)));
        s.selection = 2;
        assert!(!s.can_move(Some(1)) && !s.can_move(Some(3)));
    }

    #[test]
    fn the_page_reorders_only_the_players_own_mods() {
        let mut s = page(&[("a", false), ("b", false), ("c", false), ("core", true)]);
        // (built-in mods keep their place, as the target and as the mod moved)
        assert!(s.begin_reorder(0, 3).is_none());
        assert!(s.begin_reorder(3, 0).is_none());
        assert!(s.begin_reorder(0, 9).is_none());
        assert!(s.begin_reorder(1, 1).is_none());
        assert_eq!(s.begin_reorder(0, 2).as_deref(), Some("a"));
        let order: Vec<_> = s.rows.iter().map(|r| field(r, "id")).collect();
        assert_eq!(order, ["b", "c", "a", "core"]);
        assert_eq!(s.selection, 2);
        // (and not while a question is open, in the local-folder mode or on another section)
        s.review = Some(Default::default());
        assert!(s.begin_reorder(0, 1).is_none());
        s.review = None;
        s.basic = true;
        assert!(s.begin_reorder(0, 1).is_none());
        s.basic = false;
        s.section = Section::Discover;
        assert!(s.begin_reorder(0, 1).is_none());
    }
}
