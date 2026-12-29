use std::sync::Arc;

use arrow_array::Float64Array;
use arrow_schema::{DataType, Field};

use crate::controllers::timeseries::agg::Agg;

pub struct BandVeryHigh {
    pub frequency: f64,
}

impl Agg for BandVeryHigh {
    fn schema_field(&self) -> Field {
        Field::new("band_very_high", DataType::Float64, false)
    }

    fn array_ref(&self, values: &[Vec<f64>]) -> arrow_array::ArrayRef {
        Arc::new(Float64Array::from(
            values
                .iter()
                .map(|v| vibrations::band_very_high(v, self.frequency).unwrap_or(f64::NAN))
                .collect::<Vec<f64>>(),
        ))
    }
}
