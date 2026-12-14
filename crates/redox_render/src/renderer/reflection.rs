//! Named bind-group reflection over WGSL via naga (spec F2-13, after Diligent's
//! shader-resource-binding model): given shader source, returns every global
//! resource with its WGSL name, group/binding and kind, so callers can bind by
//! name instead of hard-coding binding numbers that drift with shader edits.
//!
//! The reflection is a pure function of the source text (parse + validate with
//! naga, the same front-end `wgpu` uses), so it needs no device.

use naga::ir::{AddressSpace, GlobalVariable, ImageClass, TypeInner};

/// What a reflected global resource is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingKind {
    /// `sampler` / `sampler_comparison`.
    Sampler,
    /// Sampled texture (`texture_*`).
    Texture,
    /// Storage texture (`texture_storage_*`).
    StorageTexture,
    /// `var<uniform>`.
    UniformBuffer,
    /// `var<storage, read|read_write>`.
    StorageBuffer,
}

/// One named global resource of a shader module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingInfo {
    /// WGSL variable name.
    pub name: String,
    /// Bind group index.
    pub group: u32,
    /// Binding index inside the group.
    pub binding: u32,
    /// Resource kind.
    pub kind: BindingKind,
}

/// Reflects all bound globals of `wgsl`, sorted by (group, binding).
/// Globals without a binding (plain module-scope variables) are skipped.
pub fn reflect_bindings(wgsl: &str) -> Result<Vec<BindingInfo>, String> {
    let module = naga::front::wgsl::parse_str(wgsl).map_err(|e| e.to_string())?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    validator.validate(&module).map_err(|e| format!("{e:?}"))?;

    let mut out = Vec::new();
    for (_handle, var) in module.global_variables.iter() {
        let Some(binding) = &var.binding else {
            continue;
        };
        out.push(BindingInfo {
            name: var.name.clone().unwrap_or_default(),
            group: binding.group,
            binding: binding.binding,
            kind: binding_kind(&module, var),
        });
    }
    out.sort_by_key(|b| (b.group, b.binding));
    Ok(out)
}

/// Finds a binding by WGSL name (first match in group/binding order).
pub fn find_binding<'a>(bindings: &'a [BindingInfo], name: &str) -> Option<&'a BindingInfo> {
    bindings.iter().find(|b| b.name == name)
}

fn binding_kind(module: &naga::ir::Module, var: &GlobalVariable) -> BindingKind {
    match var.space {
        AddressSpace::Uniform => BindingKind::UniformBuffer,
        AddressSpace::Storage { .. } => BindingKind::StorageBuffer,
        _ => match pointee(module, var) {
            TypeInner::Sampler { .. } => BindingKind::Sampler,
            TypeInner::Image {
                class: ImageClass::Storage { .. },
                ..
            } => BindingKind::StorageTexture,
            _ => BindingKind::Texture,
        },
    }
}

fn pointee<'m>(module: &'m naga::ir::Module, var: &GlobalVariable) -> &'m TypeInner {
    let ty = &module.types[var.ty].inner;
    match ty {
        TypeInner::Pointer { base, .. } => &module.types[*base].inner,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::{BindingKind, find_binding, reflect_bindings};

    const SAMPLE: &str = r#"
        @group(0) @binding(0) var<uniform> params: vec4<f32>;
        @group(0) @binding(1) var tex: texture_2d<f32>;
        @group(0) @binding(2) var samp: sampler;
        @group(1) @binding(0) var<storage, read> items: array<f32>;
        @group(1) @binding(1) var out_img: texture_storage_2d<rgba8unorm, write>;

        @vertex
        fn vs_main() -> @builtin(position) vec4<f32> { return vec4<f32>(params); }

        @fragment
        fn fs_main() {
            _ = textureSample(tex, samp, vec2<f32>(0.0));
            _ = items[0];
            textureStore(out_img, vec2<i32>(0), vec4<f32>(1.0));
        }
    "#;

    #[test]
    fn reflects_named_bindings_in_order() {
        let bindings = reflect_bindings(SAMPLE).expect("reflect");
        let got: Vec<(&str, u32, u32, BindingKind)> = bindings
            .iter()
            .map(|b| (b.name.as_str(), b.group, b.binding, b.kind))
            .collect();
        assert_eq!(
            got,
            vec![
                ("params", 0, 0, BindingKind::UniformBuffer),
                ("tex", 0, 1, BindingKind::Texture),
                ("samp", 0, 2, BindingKind::Sampler),
                ("items", 1, 0, BindingKind::StorageBuffer),
                ("out_img", 1, 1, BindingKind::StorageTexture),
            ]
        );
        assert_eq!(find_binding(&bindings, "tex").map(|b| b.binding), Some(1));
        assert!(find_binding(&bindings, "missing").is_none());
    }

    #[test]
    fn invalid_wgsl_is_an_error() {
        assert!(reflect_bindings("this is not wgsl").is_err());
    }
}
