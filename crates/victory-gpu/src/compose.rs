//! Two presented planes as one image: the console's display puts the second
//! (the interface) over the first (the scene), each scaled to the screen.
//! the title presents so on Series S.
//!
//! From the codec-d/cool_fox fork (641835a4, 581b0cb9).
//!
//! `VICTORY_SHADOW_LIFT=<0 to 0.3>` brightens the darkest pixels of the
//! scene and `VICTORY_EXPOSURE=<-2 to 2, in stops>` makes it brighter or
//! darker, both before the interface is put over it. A frame of one plane is
//! then drawn instead of copied. Ported from Darner (tyr0nsur/Darner,
//! 9cc0f3d and its GRAY SHADOW LIFT).

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{PCSTR, s};

use crate::host::Host;

const SOURCE: &str = r#"
#define RS "DescriptorTable(SRV(t0, numDescriptors=2), visibility=SHADER_VISIBILITY_PIXEL), RootConstants(num32BitConstants=2, b0, visibility=SHADER_VISIBILITY_PIXEL), StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP)"
Texture2D<float4> scene : register(t0);
Texture2D<float4> over : register(t1);
SamplerState smooth_ : register(s0);
cbuffer Grade : register(b0) { float shadow_lift; float exposure; };
// The scene as asked: its light scaled (gamma 2.2), then its darkest pixels
// raised. Bright and saturated colours keep theirs. (0 and 1: as it is.)
float3 graded(float3 c) {
    if (exposure != 1.0) c = pow(pow(max(c, 0), 2.2) * exposure, 1.0 / 2.2);
    float dark = saturate(1.0 - 2.0 * max(c.r, max(c.g, c.b)));
    return c + shadow_lift * dark * dark;
}
struct V { float4 at : SV_Position; float2 uv : TEXCOORD0; };
[RootSignature(RS)]
V vs(uint id : SV_VertexID) {
    V v;
    v.uv = float2((id << 1) & 2, id & 2);
    v.at = float4(v.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}
[RootSignature(RS)]
float4 ps(V v) : SV_Target {
    float4 s = scene.SampleLevel(smooth_, v.uv, 0);
    float4 o = over.SampleLevel(smooth_, v.uv, 0);
    return float4(saturate(o.rgb + graded(s.rgb) * (1 - saturate(o.a))), 1);
}
// The second plane alone, scaled (its colour stays multiplied by its alpha).
[RootSignature(RS)]
float4 alone(V v) : SV_Target {
    return saturate(over.SampleLevel(smooth_, v.uv, 0));
}
// The scene alone, graded.
[RootSignature(RS)]
float4 single(V v) : SV_Target {
    float4 s = scene.SampleLevel(smooth_, v.uv, 0);
    return float4(saturate(graded(s.rgb)), s.a);
}
"#;

/// The shadow lift `VICTORY_SHADOW_LIFT` asks for: 0 (also unset) to 0.3.
fn parse_lift(value: Option<&str>) -> f32 {
    parse_number(value).clamp(0.0, 0.3)
}

/// The factor on linear light `VICTORY_EXPOSURE` asks for: an offset in
/// stops, -2 to 2; unset is 1.
fn parse_exposure(value: Option<&str>) -> f32 {
    parse_number(value).clamp(-2.0, 2.0).exp2()
}

fn parse_number(value: Option<&str>) -> f32 {
    value
        .and_then(|s| s.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
}

/// `[shadow lift, factor on light]` as asked (read once).
fn grade() -> [f32; 2] {
    static GRADE: std::sync::OnceLock<[f32; 2]> = std::sync::OnceLock::new();
    *GRADE.get_or_init(|| {
        let var = |name: &str| std::env::var(name).ok();
        let grade = [
            parse_lift(var("VICTORY_SHADOW_LIFT").as_deref()),
            parse_exposure(var("VICTORY_EXPOSURE").as_deref()),
        ];
        if grade != [0.0, 1.0] {
            tracing::info!(
                shadow_lift = grade[0],
                light = grade[1],
                "the scene is graded before the interface (VICTORY_SHADOW_LIFT, VICTORY_EXPOSURE)"
            );
        }
        grade
    })
}

/// The view a frame of one plane is graded through into a swap chain of
/// `back`; `None` if nothing was asked, or the frame is not stored as the
/// display shows it in 8 bits (it is then copied as before).
pub(crate) fn graded_view(desc: &D3D12_RESOURCE_DESC, back: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    if grade() == [0.0, 1.0] {
        return None;
    }
    view(desc).filter(|v| {
        *v == back && matches!(*v, DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM)
    })
}

pub(crate) struct Composer {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    alone: ID3D12PipelineState,
    single: ID3D12PipelineState,
    /// [`grade`].
    grade: [f32; 2],
    views: Vec<ID3D12DescriptorHeap>,
    step: u32,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Composer {}
// SAFETY: as above.
unsafe impl Sync for Composer {}

fn compile(entry: PCSTR, target: PCSTR) -> windows::core::Result<ID3DBlob> {
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; the out pointer is
    // ours.
    unsafe {
        D3DCompile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            s!("compose"),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            None,
        )?;
    }
    code.ok_or_else(windows::core::Error::empty)
}

impl Composer {
    pub(crate) fn new(host: &Host, format: DXGI_FORMAT) -> windows::core::Result<Self> {
        let single = compile(s!("single"), s!("ps_5_1"))?;
        let (vs, ps, alone) = (
            compile(s!("vs"), s!("vs_5_1"))?,
            compile(s!("ps"), s!("ps_5_1"))?,
            compile(s!("alone"), s!("ps_5_1"))?,
        );
        // SAFETY: the blobs' own bytes, alive through the calls.
        unsafe {
            let bytes = |b: &ID3DBlob| {
                std::slice::from_raw_parts(b.GetBufferPointer().cast::<u8>(), b.GetBufferSize())
            };
            let device = &host.device;
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes(&vs))?;
            let code = |b: &ID3DBlob| D3D12_SHADER_BYTECODE {
                pShaderBytecode: b.GetBufferPointer(),
                BytecodeLength: b.GetBufferSize(),
            };
            let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                VS: code(&vs),
                PS: code(&ps),
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            };
            desc.RTVFormats[0] = format;
            desc.BlendState.RenderTarget[0].RenderTargetWriteMask =
                D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let pso = device.CreateGraphicsPipelineState(&desc)?;
            desc.PS = code(&alone);
            let alone = device.CreateGraphicsPipelineState(&desc)?;
            desc.PS = code(&single);
            let single = device.CreateGraphicsPipelineState(&desc)?;
            Ok(Composer {
                root,
                pso,
                alone,
                single,
                grade: grade(),
                views: Vec::new(),
                step: device
                    .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV),
            })
        }
    }

    /// Each presenter command-list slot owns its own pair of SRVs. The swap
    /// chain may have several outstanding presents; the slot is selected by
    /// the completion fence, and its descriptors are only overwritten on reuse.
    pub(crate) fn record(
        &mut self,
        host: &Host,
        slot: usize,
        list: &ID3D12GraphicsCommandList,
        planes: [(&ID3D12Resource, DXGI_FORMAT); 2],
        back: &ID3D12Resource,
        size: (u32, u32),
    ) -> windows::core::Result<()> {
        let pso = self.pso.clone();
        self.draw(host, slot, list, planes, back, size, None, &pso)
    }

    /// As [`Composer::record`], into the box `inside` (left, top, width,
    /// height) of `back`, which is of `size`, the rest cleared to black
    /// (`crate::pillarbox`: a full screen window of another shape than the
    /// frame).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_inside(
        &mut self,
        host: &Host,
        slot: usize,
        list: &ID3D12GraphicsCommandList,
        planes: [(&ID3D12Resource, DXGI_FORMAT); 2],
        back: &ID3D12Resource,
        size: (u32, u32),
        inside: (u32, u32, u32, u32),
    ) -> windows::core::Result<()> {
        let pso = self.pso.clone();
        self.draw(host, slot, list, planes, back, size, Some(inside), &pso)
    }

    /// `over` alone, scaled onto `to` of `size`, which is a render target in
    /// the composer's format; `over` is readable by the pixel stage. In one
    /// slot either this or [`Composer::record`].
    pub(crate) fn scale(
        &mut self,
        host: &Host,
        slot: usize,
        list: &ID3D12GraphicsCommandList,
        over: (&ID3D12Resource, DXGI_FORMAT),
        to: &ID3D12Resource,
        size: (u32, u32),
    ) -> windows::core::Result<()> {
        let pso = self.alone.clone();
        self.draw(host, slot, list, [over, over], to, size, None, &pso)
    }

    /// `scene` alone, graded, over `back` of `size`, or into the box `inside`
    /// of it as [`Composer::record_inside`] does. In one slot only one of
    /// these records.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_graded(
        &mut self,
        host: &Host,
        slot: usize,
        list: &ID3D12GraphicsCommandList,
        scene: (&ID3D12Resource, DXGI_FORMAT),
        back: &ID3D12Resource,
        size: (u32, u32),
        inside: Option<(u32, u32, u32, u32)>,
    ) -> windows::core::Result<()> {
        let pso = self.single.clone();
        self.draw(host, slot, list, [scene, scene], back, size, inside, &pso)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        host: &Host,
        slot: usize,
        list: &ID3D12GraphicsCommandList,
        planes: [(&ID3D12Resource, DXGI_FORMAT); 2],
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        inside: Option<(u32, u32, u32, u32)>,
        pso: &ID3D12PipelineState,
    ) -> windows::core::Result<()> {
        let (left, top, w, h) = inside.unwrap_or((0, 0, width, height));
        while self.views.len() <= slot {
            let heap = unsafe {
                host.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: 2,
                        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                        NodeMask: 0,
                    })?
            };
            self.views.push(heap);
        }
        let views = &self.views[slot];
        // SAFETY: an open list; the views are made in slots no frame in flight
        // reads; live textures.
        unsafe {
            let (cpu, gpu) = (
                views.GetCPUDescriptorHandleForHeapStart(),
                views.GetGPUDescriptorHandleForHeapStart(),
            );
            for (i, plane) in planes.iter().enumerate() {
                let at = D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: cpu.ptr + (i * self.step as usize),
                };
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: plane.1,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV {
                            MipLevels: 1,
                            ..Default::default()
                        },
                    },
                };
                host.device
                    .CreateShaderResourceView(Some(plane.0), Some(&desc), at);
            }
            let rtv = host.rtv(Some(back), None);
            if inside.is_some() {
                list.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 1.0], None);
            }
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.SetDescriptorHeaps(&[Some(views.clone())]);
            list.SetGraphicsRootSignature(&self.root);
            list.SetPipelineState(pso);
            list.SetGraphicsRootDescriptorTable(0, gpu);
            list.SetGraphicsRoot32BitConstants(1, 2, self.grade.as_ptr().cast(), 0);
            list.IASetPrimitiveTopology(
                windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            );
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: left as f32,
                TopLeftY: top as f32,
                Width: w as f32,
                Height: h as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]);
            list.RSSetScissorRects(&[windows::Win32::Foundation::RECT {
                left: left as i32,
                top: top as i32,
                right: (left + w) as i32,
                bottom: (top + h) as i32,
            }]);
            list.DrawInstanced(3, 1, 0, 0);
        }
        Ok(())
    }
}

/// Select a legal float-sampled view of a display plane, preserving a typed
/// resource's format. Typeless resources use the corresponding display type.
pub(crate) fn view(d: &D3D12_RESOURCE_DESC) -> Option<DXGI_FORMAT> {
    if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || d.DepthOrArraySize != 1
        || d.SampleDesc.Count != 1
        || d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
    {
        return None;
    }
    match d.Format.0 {
        9 => Some(DXGI_FORMAT_R16G16B16A16_FLOAT),
        23 => Some(DXGI_FORMAT_R10G10B10A2_UNORM),
        27 => Some(DXGI_FORMAT_R8G8B8A8_UNORM),
        90 => Some(DXGI_FORMAT_B8G8R8A8_UNORM),
        10 | 11 | 13 | 24 | 26 | 28 | 29 | 31 | 67 | 87 | 91 => Some(d.Format),
        _ => None,
    }
}

#[cfg(all(test, feature = "diagnostics"))]
mod tests {
    use super::*;

    #[test]
    fn composes_scaled_premultiplied_plane_on_gpu() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipping display-plane readback: no D3D12 device");
            return;
        };
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let mut compositor = Composer::new(host, format).unwrap();
        let list = host.new_list().unwrap();
        let texture = |width: u64| -> ID3D12Resource {
            let mut resource = None;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: width,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            unsafe {
                host.device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES {
                            Type: D3D12_HEAP_TYPE_DEFAULT,
                            ..Default::default()
                        },
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_RENDER_TARGET,
                        None,
                        &mut resource,
                    )
                    .unwrap()
            };
            resource.unwrap()
        };
        // A half-red base at one resolution. The overlay at output resolution
        // contains transparent, half-opaque green and fully opaque blue pixels.
        let base = texture(1);
        let overlay = texture(3);
        let output = texture(3);
        let target = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let read = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        let cmds = &list.list;
        unsafe {
            cmds.ClearRenderTargetView(host.rtv(Some(&base), None), &[0.5, 0.0, 0.0, 1.0], None);
            let overlay_rtv = host.rtv(Some(&overlay), None);
            let colors = [
                [0.0, 0.0, 0.0, 0.0],
                [0.0, 0.5, 0.0, 0.5],
                [0.0, 0.0, 1.0, 1.0],
            ];
            for (i, color) in colors.iter().enumerate() {
                let rect = windows::Win32::Foundation::RECT {
                    left: i as i32,
                    right: i as i32 + 1,
                    top: 0,
                    bottom: 1,
                };
                cmds.ClearRenderTargetView(overlay_rtv, color, Some(&[rect]));
            }
            cmds.ResourceBarrier(&[
                crate::host::transition(&base, target, read),
                crate::host::transition(&overlay, target, read),
            ]);
            compositor
                .record(
                    host,
                    0,
                    cmds,
                    [(&base, format), (&overlay, format)],
                    &output,
                    (3, 1),
                )
                .unwrap();
            cmds.ResourceBarrier(&[crate::host::transition(
                &output,
                target,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let (buffer, footprint) =
                crate::capture::read_back(&host.device, cmds, &output).unwrap();
            list.close();
            host.execute(&[&list]);
            host.device.GetDeviceRemovedReason().unwrap();
            let mut mapped = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut mapped)).unwrap();
            let start = mapped.cast::<u8>().add(footprint.Offset as usize);
            let pixels: [u8; 12] = std::slice::from_raw_parts(start, 12).try_into().unwrap();
            buffer.Unmap(0, None);
            for (actual, expected) in pixels
                .iter()
                .zip([128, 0, 0, 255, 64, 128, 0, 255, 0, 0, 255, 255])
            {
                assert!(
                    actual.abs_diff(expected) <= 1,
                    "unexpected composite {pixels:?}"
                );
            }
            eprintln!("D3D12 display-plane readback RGBA: {pixels:?}");
        }
    }

    /// Two planes drawn into the box of a wider back buffer: the frame in the
    /// middle at its own size, black on both sides whatever was there.
    #[test]
    fn composes_into_a_box_with_black_around_it_on_gpu() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipping boxed composite: no D3D12 device");
            return;
        };
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let mut compositor = Composer::new(host, format).unwrap();
        let list = host.new_list().unwrap();
        let texture = |width: u64| -> ID3D12Resource {
            let mut resource = None;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: width,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            // SAFETY: plain creation.
            unsafe {
                host.device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES {
                            Type: D3D12_HEAP_TYPE_DEFAULT,
                            ..Default::default()
                        },
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_RENDER_TARGET,
                        None,
                        &mut resource,
                    )
                    .unwrap()
            };
            resource.unwrap()
        };
        // A red frame with nothing over it, 3 wide, into a window 7 wide that
        // holds white before.
        let (base, overlay, output) = (texture(3), texture(3), texture(7));
        let target = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let read = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
        let cmds = &list.list;
        let inside = crate::pillarbox::fit((3, 1), (7, 1));
        assert_eq!(inside, (2, 0, 3, 1));
        // SAFETY: an open list, live textures in the states said.
        unsafe {
            cmds.ClearRenderTargetView(host.rtv(Some(&base), None), &[1.0, 0.0, 0.0, 1.0], None);
            cmds.ClearRenderTargetView(host.rtv(Some(&overlay), None), &[0.0; 4], None);
            cmds.ClearRenderTargetView(host.rtv(Some(&output), None), &[1.0; 4], None);
            cmds.ResourceBarrier(&[
                crate::host::transition(&base, target, read),
                crate::host::transition(&overlay, target, read),
            ]);
            compositor
                .record_inside(
                    host,
                    0,
                    cmds,
                    [(&base, format), (&overlay, format)],
                    &output,
                    (7, 1),
                    inside,
                )
                .unwrap();
            cmds.ResourceBarrier(&[crate::host::transition(
                &output,
                target,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let (buffer, footprint) =
                crate::capture::read_back(&host.device, cmds, &output).unwrap();
            list.close();
            host.execute(&[&list]);
            host.device.GetDeviceRemovedReason().unwrap();
            let mut mapped = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut mapped)).unwrap();
            let start = mapped.cast::<u8>().add(footprint.Offset as usize);
            let pixels: Vec<[u8; 4]> = std::slice::from_raw_parts(start, 28)
                .chunks(4)
                .map(|c| [c[0], c[1], c[2], c[3]])
                .collect();
            buffer.Unmap(0, None);
            let (black, red) = ([0, 0, 0, 255], [255, 0, 0, 255]);
            assert_eq!(pixels, [black, black, red, red, red, black, black]);
        }
    }

    /// A graded frame of one plane: dark texels are raised, bright ones and
    /// the factor of one leave theirs.
    #[test]
    fn grades_a_single_plane_on_gpu() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipping graded frame: no D3D12 device");
            return;
        };
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let mut compositor = Composer::new(host, format).unwrap();
        compositor.grade = [0.2, 1.0];
        let list = host.new_list().unwrap();
        let texture = || -> ID3D12Resource {
            let mut resource = None;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 2,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            // SAFETY: plain creation on our device.
            unsafe {
                host.device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES {
                            Type: D3D12_HEAP_TYPE_DEFAULT,
                            ..Default::default()
                        },
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_RENDER_TARGET,
                        None,
                        &mut resource,
                    )
                    .unwrap()
            };
            resource.unwrap()
        };
        let (scene, output) = (texture(), texture());
        let target = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let cmds = &list.list;
        // SAFETY: an open list and live textures in the states given.
        unsafe {
            let rtv = host.rtv(Some(&scene), None);
            for (i, v) in [0.0f32, 0.8].into_iter().enumerate() {
                let rect = windows::Win32::Foundation::RECT {
                    left: i as i32,
                    right: i as i32 + 1,
                    top: 0,
                    bottom: 1,
                };
                cmds.ClearRenderTargetView(rtv, &[v, v, v, 1.0], Some(&[rect]));
            }
            cmds.ResourceBarrier(&[crate::host::transition(
                &scene,
                target,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            )]);
            compositor
                .record_graded(host, 0, cmds, (&scene, format), &output, (2, 1), None)
                .unwrap();
            cmds.ResourceBarrier(&[crate::host::transition(
                &output,
                target,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let (buffer, footprint) =
                crate::capture::read_back(&host.device, cmds, &output).unwrap();
            list.close();
            host.execute(&[&list]);
            host.device.GetDeviceRemovedReason().unwrap();
            let mut mapped = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut mapped)).unwrap();
            let start = mapped.cast::<u8>().add(footprint.Offset as usize);
            let pixels: [u8; 8] = std::slice::from_raw_parts(start, 8).try_into().unwrap();
            buffer.Unmap(0, None);
            for (actual, expected) in pixels.iter().zip([51u8, 51, 51, 255, 204, 204, 204, 255]) {
                assert!(actual.abs_diff(expected) <= 1, "unexpected {pixels:?}");
            }
        }
    }

    /// The interface plane alone, brought to another size: its colours and
    /// its alpha as they are, and between its texels what lies between.
    #[test]
    fn scales_a_plane_alone_on_gpu() {
        let Some(host) = crate::host::host() else {
            eprintln!("skipping plane scaling readback: no D3D12 device");
            return;
        };
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let mut compositor = Composer::new(host, format).unwrap();
        let list = host.new_list().unwrap();
        let texture = |width: u64| -> ID3D12Resource {
            let mut resource = None;
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: width,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            // SAFETY: plain creation on our device.
            unsafe {
                host.device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES {
                            Type: D3D12_HEAP_TYPE_DEFAULT,
                            ..Default::default()
                        },
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_RENDER_TARGET,
                        None,
                        &mut resource,
                    )
                    .unwrap()
            };
            resource.unwrap()
        };
        // Six texels to four, as 3840 to 2560: each takes one and a half.
        let (plane, output) = (texture(6), texture(4));
        let target = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let cmds = &list.list;
        // SAFETY: an open list and live textures in the states given.
        unsafe {
            let rtv = host.rtv(Some(&plane), None);
            let half = [0.0, 0.5, 0.0, 0.5];
            for i in 0..6 {
                let color = if i < 3 { [0.0; 4] } else { half };
                let rect = windows::Win32::Foundation::RECT {
                    left: i,
                    right: i + 1,
                    top: 0,
                    bottom: 1,
                };
                cmds.ClearRenderTargetView(rtv, &color, Some(&[rect]));
            }
            cmds.ClearRenderTargetView(
                host.rtv(Some(&output), None),
                &[1.0, 1.0, 1.0, 1.0],
                None,
            );
            cmds.ResourceBarrier(&[crate::host::transition(
                &plane,
                target,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            )]);
            compositor
                .scale(host, 0, cmds, (&plane, format), &output, (4, 1))
                .unwrap();
            cmds.ResourceBarrier(&[crate::host::transition(
                &output,
                target,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let (buffer, footprint) =
                crate::capture::read_back(&host.device, cmds, &output).unwrap();
            list.close();
            host.execute(&[&list]);
            host.device.GetDeviceRemovedReason().unwrap();
            let mut mapped = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut mapped)).unwrap();
            let start = mapped.cast::<u8>().add(footprint.Offset as usize);
            let pixels: [u8; 16] = std::slice::from_raw_parts(start, 16).try_into().unwrap();
            buffer.Unmap(0, None);
            // Texel centres 0.25, 1.75, 3.25, 4.75 of the six.
            let wanted = [0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 0, 128, 0, 128, 0, 128];
            for (actual, expected) in pixels.iter().zip(wanted) {
                assert!(actual.abs_diff(expected) <= 1, "unexpected {pixels:?}");
            }
        }
    }
}

#[cfg(test)]
mod grade_tests {
    use super::*;

    #[test]
    fn the_asked_grade_is_parsed_and_bounded() {
        for off in [None, Some(""), Some("abc"), Some("NaN"), Some("inf")] {
            assert_eq!((parse_lift(off), parse_exposure(off)), (0.0, 1.0), "{off:?}");
        }
        assert_eq!(parse_lift(Some(" 0.06 ")), 0.06);
        assert_eq!(parse_lift(Some("-1")), 0.0);
        assert_eq!(parse_lift(Some("9")), 0.3);
        assert_eq!(parse_exposure(Some("+1")), 2.0);
        assert_eq!(parse_exposure(Some("-1")), 0.5);
        assert_eq!(parse_exposure(Some("9")), 4.0);
    }
}
