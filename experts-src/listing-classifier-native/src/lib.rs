//! Native listing classifier: a byte-for-byte reimplementation of the scikit-learn feature
//! pipeline the model was trained with, plus the wide & deep network's forward pass.

pub mod features;
pub use aurioun_kernels as kernels;
pub mod model;

pub use model::{Classifier, Prediction};
