//! `VICTORY_MIP_BIAS=<number>` (off unless set): a texture LOD bias added to
//! the samplers the title makes, so textures stay sharper under an upscaler
//! (below 0; -1 is one mip level finer). Kept as the title made them:
//! comparison, minimum and maximum reduction and point samplers, and those
//! whose LOD range is flat. After tyr0nsur/Darner's `DARNER_MIP_BIAS`
//! (GPL-3.0-or-later), numbers only.

use windows::Win32::Graphics::Direct3D12::*;

/// The offset a value names: a finite number within D3D12's range, else 0.
fn parse(value: &str) -> f32 {
    match value.trim().parse::<f32>() {
        Ok(v) if v.is_finite() => v.clamp(-16.0, 16.0),
        _ => 0.0,
    }
}

/// `desc` with `offset` added to its bias, or as it was when it is one of the
/// kinds kept.
fn apply(mut desc: D3D12_SAMPLER_DESC, offset: f32) -> D3D12_SAMPLER_DESC {
    let filter = desc.Filter.0;
    let reduction = (filter >> 7) & 3;
    let point = filter & 0x40 == 0 && filter & 0x14 == 0;
    if offset == 0.0
        || reduction != 0
        || desc.ComparisonFunc != D3D12_COMPARISON_FUNC_NEVER
        || desc.MinLOD >= desc.MaxLOD
        || point
    {
        return desc;
    }
    let bias = if desc.MipLODBias.is_nan() { 0.0 } else { desc.MipLODBias };
    desc.MipLODBias = (bias + offset).clamp(D3D12_MIP_LOD_BIAS_MIN, D3D12_MIP_LOD_BIAS_MAX);
    desc
}

/// The sampler the title made, with the asked offset on its bias.
pub(crate) fn adjust(desc: D3D12_SAMPLER_DESC) -> D3D12_SAMPLER_DESC {
    static OFFSET: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    let offset = *OFFSET.get_or_init(|| {
        let offset = std::env::var("VICTORY_MIP_BIAS").map_or(0.0, |v| parse(&v));
        if offset != 0.0 {
            tracing::info!(offset, "the title's samplers take a texture LOD bias (VICTORY_MIP_BIAS)");
        }
        offset
    });
    apply(desc, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_filtered_samplers_take_the_bias() {
        let linear = D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: 1000.0,
            MipLODBias: 0.25,
            ..Default::default()
        };
        assert_eq!(apply(linear, -1.0).MipLODBias, -0.75);
        assert_eq!(apply(linear, -99.0).MipLODBias, D3D12_MIP_LOD_BIAS_MIN);
        let aniso = D3D12_SAMPLER_DESC { Filter: D3D12_FILTER_ANISOTROPIC, ..linear };
        assert_eq!(apply(aniso, -1.0).MipLODBias, -0.75);
        for kept in [
            D3D12_SAMPLER_DESC { Filter: D3D12_FILTER_MIN_MAG_MIP_POINT, ..linear },
            D3D12_SAMPLER_DESC { Filter: D3D12_FILTER_COMPARISON_MIN_MAG_MIP_LINEAR, ..linear },
            D3D12_SAMPLER_DESC { Filter: D3D12_FILTER_MINIMUM_MIN_MAG_MIP_LINEAR, ..linear },
            D3D12_SAMPLER_DESC { MaxLOD: 0.0, ..linear },
        ] {
            assert_eq!(apply(kept, -1.0).MipLODBias, 0.25);
        }
        assert_eq!((parse(""), parse("x"), parse("NaN"), parse(" -0.5 ")), (0.0, 0.0, 0.0, -0.5));
    }
}
