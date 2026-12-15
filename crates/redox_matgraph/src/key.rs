//! Stable keys of shader variants (MAT-02 step 5, key part).
//!
//! The key hashes the generated WGSL with XXH3 (F9-07, ADR 0015), so it depends on the
//! graph's content and on the pass and features, but not on the graph name. XXH3 keeps the
//! key stable across runs (the std hasher is randomly seeded and must not be used here).

use std::hash::Hasher;

use crate::codegen::{CodegenOptions, generate};
use crate::ir::Ir;

/// Identifier of one shader variant of a material graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShaderKey(pub u64);

/// Key of the variant of `ir` built with `opts`.
pub fn variant_key(ir: &Ir, opts: &CodegenOptions) -> ShaderKey {
    let generated = generate(ir, opts);
    let mut hasher = xxhash_rust::xxh3::Xxh3::new();
    hasher.write(generated.uniform_wgsl.as_bytes());
    hasher.write(generated.wgsl.as_bytes());
    ShaderKey(hasher.finish())
}
