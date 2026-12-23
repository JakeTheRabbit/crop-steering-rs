//! Whose turn it is to move hardware. Shots run one at a time over the whole facility; a dose or a
//! valve test only keeps out what shares a device with it. First come, first served. STOP ALL does
//! not ask here.
use crate::gate::lock;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

struct Claim {
    id: u64,
    shot: bool,
    entities: HashSet<String>,
}

#[derive(Default)]
struct Queue {
    next: u64,
    claims: Vec<Claim>,
}

#[derive(Default)]
pub struct Turns {
    queue: Mutex<Queue>,
}

/// A place in the queue, given up when dropped.
pub struct Turn {
    turns: Arc<Turns>,
    id: u64,
}

impl Turns {
    pub fn queue(self: &Arc<Self>, shot: bool, entities: HashSet<String>) -> Turn {
        let mut q = lock(&self.queue);
        q.next += 1;
        let id = q.next;
        q.claims.push(Claim { id, shot, entities });
        Turn {
            turns: self.clone(),
            id,
        }
    }

    /// Anything has or awaits a turn.
    pub fn busy(&self) -> bool {
        !lock(&self.queue).claims.is_empty()
    }

    /// A turn at once, or None while anything else needs the same hardware.
    pub fn now(self: &Arc<Self>, shot: bool, entities: HashSet<String>) -> Option<Turn> {
        let turn = self.queue(shot, entities);
        turn.ready().then_some(turn)
    }
}

impl Turn {
    /// Nothing ahead in the queue is in the way.
    pub fn ready(&self) -> bool {
        let q = lock(&self.turns.queue);
        let Some(mine) = q.claims.iter().find(|c| c.id == self.id) else {
            return false;
        };
        q.claims
            .iter()
            .take_while(|c| c.id != self.id)
            .all(|c| !(c.shot && mine.shot) && c.entities.is_disjoint(&mine.entities))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        lock(&self.turns.queue).claims.retain(|c| c.id != self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(e: &[&str]) -> HashSet<String> {
        e.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn shots_go_one_at_a_time_and_a_dose_elsewhere_does_not_stop_them() {
        let turns = Arc::new(Turns::default());
        let shot_a = turns.queue(true, set(&["switch.pump_a"]));
        let shot_b = turns.queue(true, set(&["switch.pump_b"]));
        assert!(shot_a.ready() && !shot_b.ready());
        assert!(turns.now(false, set(&["switch.pump_a"])).is_none());
        let dose_c = turns.now(false, set(&["switch.pump_c"])).unwrap();
        drop(shot_a);
        assert!(shot_b.ready() && dose_c.ready());
    }

    #[test]
    fn a_waiting_dose_is_not_overtaken_on_its_own_plumbing() {
        let turns = Arc::new(Turns::default());
        let shot = turns.queue(true, set(&["switch.pump_a"]));
        let dose = turns.queue(false, set(&["switch.pump_a"]));
        let next = turns.queue(true, set(&["switch.pump_a"]));
        drop(shot);
        assert!(dose.ready() && !next.ready());
        drop(dose);
        assert!(next.ready());
    }
}
