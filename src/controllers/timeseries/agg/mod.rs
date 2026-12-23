pub mod first;

use std::time::Duration;

use arrow_array::ArrayRef;
use arrow_schema::Field;

use crate::controllers::timeseries::Point;

pub trait Agg: Send {
    fn schema_field(&self) -> Field;
    fn array_ref(&self, values: &[Vec<f64>]) -> ArrayRef;
}

type VecPair = (Vec<i64>, Vec<f64>);

fn merge_vecpair(mut a: VecPair, b: VecPair) -> VecPair {
    a.0.extend(b.0);
    a.1.extend(b.1);
    a
}

#[derive(Default)]
pub struct Window {
    hop_us: i64,
    prev: Option<VecPair>,
    cur: Option<VecPair>,
}

impl Window {
    pub fn new(hop: Duration) -> Self {
        Self {
            hop_us: (hop.as_micros() as i64),
            ..Default::default()
        }
    }

    pub fn push(&mut self, p: Point) -> Option<VecPair> {
        let mut result: Option<VecPair> = None;

        let (ts, val) = (p.ts, p.value);

        if let Some(cur) = &self.cur
            && cur
                .0
                .first()
                .map(|start| ts >= start + self.hop_us)
                .unwrap_or_default()
        {
            result = self
                .prev
                .take()
                .map(|prev| merge_vecpair(prev, cur.clone()));
            self.prev = self.cur.take();
        }

        match self.cur.as_mut() {
            Some(cur) => {
                cur.0.push(ts);
                cur.1.push(val);
            }
            None => self.cur = Some((vec![ts], vec![val])),
        }

        result
    }

    /// Emits whatever is still buffered, merged the way a roll would emit it.
    /// Call when the stream ends; afterwards the window is empty.
    pub fn flush(&mut self) -> Option<VecPair> {
        match (self.prev.take(), self.cur.take()) {
            (_, None) => None,
            (None, Some(cur)) => Some(cur),
            (Some(prev), Some(cur)) => Some(merge_vecpair(prev, cur)),
        }
    }
}

#[cfg(test)]
mod tests;
