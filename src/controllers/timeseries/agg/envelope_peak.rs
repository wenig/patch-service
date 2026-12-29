use std::sync::Arc;

use arrow_array::Float64Array;
use arrow_schema::{DataType, Field};

use crate::controllers::timeseries::agg::Agg;

pub struct EnvelopePeak {
    pub frequency: f64,
}

impl Agg for EnvelopePeak {
    fn schema_field(&self) -> Field {
        Field::new("envelope_peak", DataType::Float64, false)
    }

    fn array_ref(&self, values: &[Vec<f64>]) -> arrow_array::ArrayRef {
        Arc::new(Float64Array::from(
            values
                .iter()
                .map(|v| {
                    vibrations::envelope_peak(v, self.frequency)
                        .unwrap_or((f64::NAN, f64::NAN))
                        .0
                })
                .collect::<Vec<f64>>(),
        ))
    }
}
