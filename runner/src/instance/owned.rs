//! The state `if`, `match` and `for` instances own, carried across a
//! replacement: a component's `state` a server renders inside a route's arm
//! (a disclosure's `open`), not only the root's.
//!
//! An instance's slot is named by the keys of the `for` rows around it and
//! the slot's name, which the compiler qualifies by the component that
//! declares it (`open#<digest>`). The replacement's instance that owns a slot
//! of that name under the same row keys starts at the carried value when its
//! type still fits; any other starts at its initializer. A name two live
//! instances share under the same keys is carried to neither. Rows of a
//! virtualized list keep their own state (`collection`), and tab panels'
//! (`tabs`) by their `id`.
use super::{Active, Child, Tree, Update};
use exact_plan::{Plan, Value};
use std::collections::BTreeMap;

/// (Enclosing row keys, slot name, value) for each instance-owned slot.
pub type CarriedOwned = Vec<(Vec<String>, String, Value)>;

impl Tree {
    /// Every built instance's owned state, for a replacement to carry.
    pub(crate) fn carry_owned(&self, plan: &Plan) -> CarriedOwned {
        let mut found = BTreeMap::new();
        walk(plan, &self.children, &mut Vec::new(), &mut found);
        (found.into_iter())
            .filter_map(|((rows, name), value)| Some((rows, name, value?)))
            .collect()
    }
}

/// The carried value of the slot `name` the instance now built owns, taken
/// once, when its type still fits slot `slot`.
pub(super) fn take(u: &mut Update<'_>, slot: usize, name: &str) -> Option<Value> {
    let carried = &mut u.ids.owned;
    if carried.is_empty() {
        return None;
    }
    let at = (carried.iter()).position(|(rows, n, _)| n == name && *rows == u.row_path)?;
    let value = carried.swap_remove(at).2;
    let plan = u.env.plan;
    value.conforms(plan, plan.slots[slot].ty).then_some(value)
}

/// The key of a `for` row among its region's, as [`take`] and [`walk`] read it.
pub(super) fn row_key(key: &Value, dup: u32) -> String {
    let text = super::key_text(key).unwrap_or_default();
    if dup == 0 {
        text
    } else {
        format!("{text}#{dup}")
    }
}

type Found = BTreeMap<(Vec<String>, String), Option<Value>>;

fn walk(plan: &Plan, children: &[Child], rows: &mut Vec<String>, found: &mut Found) {
    for child in children {
        match child {
            Child::Node(node) => walk(plan, &node.children, rows, found),
            Child::Region(region) => match &region.active {
                Active::Arm { frame, roots, .. } => {
                    if let Some(slots) = &frame.row {
                        keep(plan, &slots.borrow().slots, rows, found);
                    }
                    walk(plan, roots, rows, found);
                }
                Active::Rows { rows: list } => {
                    for row in list {
                        rows.push(row_key(&row.key, row.dup));
                        if let Some(slots) = &row.slots {
                            keep(plan, &slots.borrow().slots, rows, found);
                        }
                        walk(plan, &row.roots, rows, found);
                        rows.pop();
                    }
                }
            },
        }
    }
}

fn keep(plan: &Plan, slots: &BTreeMap<u32, Value>, rows: &[String], found: &mut Found) {
    for (&slot, value) in slots {
        let name = plan.str(plan.slots[slot as usize].name).to_string();
        found
            .entry((rows.to_vec(), name))
            .and_modify(|seen| *seen = None)
            .or_insert_with(|| Some(value.clone()));
    }
}
