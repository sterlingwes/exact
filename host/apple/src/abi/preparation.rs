//! A candidate may commit only while its carried state, launch geometry and preferences are current.
use super::*;
impl<D: DataSource> Bridge<D> {
    /// Whether the live runner holds a module replacement back
    /// (`Runner::holds_replacement`). After a failed activation its waiting
    /// sends would wait for the session, and a replacement is what can
    /// recover it: only requests in flight hold then.
    pub(super) fn replacement_blocked(&self) -> bool {
        self.host.as_ref().is_some_and(|host| {
            let runner = host.runner();
            if host.activation_failed {
                runner.has_replacement_pending()
            } else {
                runner.holds_replacement()
            }
        })
    }

    /// What holds a module replacement back answers `requests`: ask again.
    /// A dev generation lets it go (`let_go`) after its window (LLP 1007 §6).
    pub(super) fn refuse_pending(&mut self) -> u32 {
        self.prepared = None;
        let refusal = self.refusal(
            "Rust/module replacement waits for pending requests and waiting sends; retry after they settle",
        );
        self.output = format!("{{\"requests\":true,{}", &refusal[1..]).into_bytes();
        self.output.len() as u32
    }

    pub(super) fn preparation_refusal(&mut self) -> Option<u32> {
        let candidate = self.prepared.as_ref()?;
        if candidate.module && !candidate.let_go && self.replacement_blocked() {
            return Some(self.refuse_pending());
        }
        let current = self.host.as_ref().map(Host::carry);
        let matches = match (&candidate.carried_from, &current) {
            (Some(before), Some(now)) => same_carried(before, now),
            (None, None) => true,
            _ => false,
        } && self.host.as_ref().is_none_or(|live| {
            let faults = candidate.host.runner().faults();
            (candidate.tree_base == TreeBase::Empty || live.viewport() == candidate.host.viewport())
                && faults.same_holds(live.runner().faults())
        });
        let (width, height) = candidate.host.viewport();
        let geometry = self.replacement_layout(width, height).geometry;
        if !matches || candidate.geometry != geometry || candidate.preferences != self.preferences {
            self.discard_plan();
            return Some(self.emit("{\"ops\":[],\"pending\":true}".into()));
        }
        None
    }

    /// Check all sessions in one owner job before the durable composition commit.
    pub fn check_prepared(&mut self) -> u32 {
        if self.prepared.is_none() {
            return self.prepare_error("no prepared plan");
        }
        self.preparation_refusal()
            .unwrap_or_else(|| self.emit("{\"ops\":[]}".into()))
    }
}

type Persisted = [(exact_plan::PersistScope, String, exact_plan::Value)];

/// `Carried::persist_initial` or `persist_rest`, compared as `same_carried` compares values.
fn same_persisted(a: &Persisted, b: &Persisted) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((ap, an, av), (bp, bn, bv))| {
            ap == bp && an == bn && exact_runner::compare::equivalent(av, bv)
        })
}

/// Value's language equality merges signed zeros; a reload must preserve
/// every distinction expressions can observe, including nested values.
fn same_carried(a: &exact_runner::Carried, b: &exact_runner::Carried) -> bool {
    use exact_runner::{
        compare::{equivalent, equivalent_all},
        Carried,
    };
    let Carried {
        generation,
        last_view_id,
        views,
        lists,
        epoch,
        fresh_state,
        router,
        data_revision,
        picked_count,
        registrations,
        live_registrations,
        shared_tokens,
        shared_claims,
        shared_visits,
        shared_ids,
        shared_file_tokens,
        keeps_answers,
        slots,
        panels,
        owned,
        resources,
        waiting,
        streams,
        watched,
        store_readers,
        fact_readers,
        clock_readers,
        epoch_at_zero,
        keepers,
        read_contents,
        now_ms,
        store,
        persist_initial,
        persist_rest,
        peer_refused,
        forgot_waiting,
        // The commit shares the live fault table (`Runner::share_faults`), so
        // a fault a long poll takes meanwhile does not hold the commit back;
        // `preparation_refusal` compares its holds (`Faults::same_holds`).
        faults: _,
        fault_arms: _,
        modes,
        uploads,
    } = a;
    generation == &b.generation
        && last_view_id == &b.last_view_id
        && views == &b.views
        && lists == &b.lists
        && epoch == &b.epoch
        && fresh_state == &b.fresh_state
        && router == &b.router
        && data_revision == &b.data_revision
        && picked_count == &b.picked_count
        && registrations == &b.registrations
        && live_registrations == &b.live_registrations
        && shared_claims == &b.shared_claims
        && shared_visits == &b.shared_visits
        && shared_ids == &b.shared_ids
        && shared_file_tokens == &b.shared_file_tokens
        && shared_tokens.len() == b.shared_tokens.len()
        && shared_tokens
            .iter()
            .zip(&b.shared_tokens)
            .all(|((an, av), (bn, bv))| an == bn && equivalent(av, bv))
        && keeps_answers == &b.keeps_answers
        && streams == &b.streams
        && watched == &b.watched
        && store_readers == &b.store_readers
        && fact_readers == &b.fact_readers
        && clock_readers == &b.clock_readers
        && epoch_at_zero.to_bits() == b.epoch_at_zero.to_bits()
        && keepers == &b.keepers
        && read_contents == &b.read_contents
        && now_ms.to_bits() == b.now_ms.to_bits()
        && store == &b.store
        && same_persisted(persist_initial, &b.persist_initial)
        && same_persisted(persist_rest, &b.persist_rest)
        && peer_refused == &b.peer_refused
        && forgot_waiting == &b.forgot_waiting
        && modes == &b.modes
        && slots.len() == b.slots.len()
        && slots
            .iter()
            .zip(&b.slots)
            .all(|((an, av), (bn, bv))| an == bn && equivalent(av, bv))
        && panels.len() == b.panels.len()
        && panels
            .iter()
            .zip(&b.panels)
            .all(|((ap, an, av), (bp, bn, bv))| ap == bp && an == bn && equivalent(av, bv))
        && owned.len() == b.owned.len()
        && owned
            .iter()
            .zip(&b.owned)
            .all(|((ar, an, av), (br, bn, bv))| ar == br && an == bn && equivalent(av, bv))
        && resources.len() == b.resources.len()
        && resources
            .iter()
            .zip(&b.resources)
            .all(|((an, asrc, aa, av), (bn, bsrc, ba, bv))| {
                an == bn && asrc == bsrc && equivalent_all(aa, ba) && equivalent(av, bv)
            })
        && waiting.len() == b.waiting.len()
        && waiting.iter().zip(&b.waiting).all(
            |((an, asrc, aa, ad, asl), (bn, bsrc, ba, bd, bsl))| {
                an == bn && asrc == bsrc && equivalent_all(aa, ba) && ad == bd && asl == bsl
            },
        )
        && uploads.len() == b.uploads.len()
        && uploads.iter().zip(&b.uploads).all(|(a, b)| {
            use exact_runner::UploadEnd::{Answered, Failed, Sent};
            a.resource == b.resource
                && a.source == b.source
                && equivalent_all(&a.args, &b.args)
                && match (&a.end, &b.end) {
                    (Answered(av), Answered(bv)) => equivalent(av, bv),
                    (Sent(at), Sent(bt)) => at == bt,
                    (Failed(af), Failed(bf)) => af == bf,
                    _ => false,
                }
        })
}
