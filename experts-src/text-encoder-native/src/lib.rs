//! Native sentence encoder for Arabic, French and English.
//!
//! Mirrors `training/aurioun_encoder.py` exactly: SentencePiece precompiled normaliser,
//! WhitespaceSplit + Metaspace, Unigram Viterbi tokenisation, BERT (post-LayerNorm)
//! forward pass and mean pooling, plus an optional linear intent head.

pub mod charsmap;
pub mod model;
pub mod tokenizer;

pub use model::{Encoder, IntentPrediction};
