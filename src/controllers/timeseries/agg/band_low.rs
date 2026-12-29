use std::sync::Arc;

use arrow_array::Float64Array;
use arrow_schema::{DataType, Field};

use crate::controllers::timeseries::agg::Agg;

pub struct BandLow {
    pub frequency: f64,
}

impl Agg for BandLow {
    fn schema_field(&self) -> Field {
        Field::new("band_low", DataType::Float64, false)
    }

    fn array_ref(&self, values: &[Vec<f64>]) -> arrow_array::ArrayRef {
        Arc::new(Float64Array::from(
            values
                .iter()
                .map(|v| vibrations::band_low(v, self.frequency).unwrap_or(f64::NAN))
                .collect::<Vec<f64>>(),
        ))
    }
}
