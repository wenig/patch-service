use std::sync::Arc;

use arrow_array::Float64Array;
use arrow_schema::{DataType, Field};

use crate::controllers::timeseries::agg::Agg;

#[allow(dead_code)]
pub struct Shaft2X {
    pub frequency: f64,
    pub rpm: f64,
}

impl Agg for Shaft2X {
    fn schema_field(&self) -> Field {
        Field::new("shaft_2x", DataType::Float64, false)
    }

    fn array_ref(&self, values: &[Vec<f64>]) -> arrow_array::ArrayRef {
        Arc::new(Float64Array::from(
            values
                .iter()
                .map(|v| vibrations::shaft_2x(v, self.rpm, self.frequency).unwrap_or(f64::NAN))
                .collect::<Vec<f64>>(),
        ))
    }
}
