//! Lucias: the trainer menu (`lucias-menu`; F4, or RB with d-pad Left)
//! laid over the picture at present, beside the F1 settings menu
//! (`super::menu`) and the F3 numbers panel (`super::panel`), in every
//! build.
//!
//! The menu's thread paints it on the CPU when it changes; here the newest
//! picture is copied into a texture of ours and drawn onto the swap chain's
//! buffer in one quad, blended (premultiplied alpha), where the panel and
//! the F1 menu are copied onto it: after the title's picture (the two
//! planes laid over each other by `crate::compose`, or the one plane
//! copied) and before `Present`, so frame generation sees it as it sees
//! them. Inside the highlight band the quad shows the picture's "selected"
//! half, so the band slides between rows with no new picture. While the
//! panel is shown the menu stands below it.
//!
//! A present asks `lucias_menu::work()` once (one atomic load) and comes
//! here only while the menu is open or a screenshot is asked for. Saved
//! frames and screenshots are read back before the menu is drawn: they show
//! the title's picture.
//!
//! Also here: what this renderer lends the menu ([`provide`]): its
//! frame-rate cap (`crate::frame`), the panel's switch,
//! the frame recorder's `rec` file and screenshots (`crate::capture`).

use std::time::Instant;

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{IUnknown, Interface};

use lucias_menu::paint::{LEFT, TOP};

use super::{Host, transition};

const SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), DescriptorTable(SRV(t0))"
cbuffer Place : register(b0) { float2 target; float2 origin; float2 size; float band_top; float band_bottom; };
Texture2D<float4> menu : register(t0);
struct V { float4 pos : SV_Position; };
[RootSignature(RS)]
V vs(uint id : SV_VertexID) {
    float2 corner = float2(id & 1, id >> 1);
    float2 px = origin + corner * size;
    V v;
    v.pos = float4(px / target * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return v;
}
[RootSignature(RS)]
float4 ps(V v) : SV_Target {
    float2 p = v.pos.xy - origin;
    int layer = (p.y >= band_top && p.y < band_bottom) ? 1 : 0;
    return menu.Load(int3(int(p.x) + layer * int(size.x), int(p.y), 0));
}
"#;

/// Uploads written in turn: the card reads one while the next is written
/// (a present sent ahead runs a frame or two after it was recorded).
const UPLOADS: usize = 4;

/// The gap between the panel and the menu below it, at a 1080-line picture.
const UNDER_PANEL: f32 = 8.0;

/// Not drawn for this long, the menu was closed in between: the highlight
/// band starts where it is, without sliding there.
const AWAY: f32 = 0.25;

fn compile(
    entry: windows::core::PCSTR,
    target: windows::core::PCSTR,
) -> windows::core::Result<ID3DBlob> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; out pointers are ours.
    let made = unsafe {
        D3DCompile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            windows::core::s!("lucias trainer menu"),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = made {
        if let Some(errors) = errors {
            // SAFETY: the blob's own bytes.
            let text = unsafe {
                std::slice::from_raw_parts(
                    errors.GetBufferPointer().cast::<u8>(),
                    errors.GetBufferSize(),
                )
            };
            tracing::warn!(errors = %String::from_utf8_lossy(text), "trainer menu shader not compiled");
        }
        return Err(e);
    }
    code.ok_or_else(windows::core::Error::empty)
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: the blob's own bytes, alive as long as it is.
    unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
    }
}

/// The pipeline for one target format.
struct Pipeline {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    format: DXGI_FORMAT,
}

fn pipeline(device: &ID3D12Device, format: DXGI_FORMAT) -> windows::core::Result<Pipeline> {
    let vs = compile(windows::core::s!("vs"), windows::core::s!("vs_5_1"))?;
    let ps = compile(windows::core::s!("ps"), windows::core::s!("ps_5_1"))?;
    // SAFETY: the blobs' own bytes (the root signature is inside them);
    // plain object creation.
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes(&vs))?;
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            LogicOpEnable: false.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
        formats[0] = format;
        let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            VS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: vs.GetBufferPointer(),
                BytecodeLength: vs.GetBufferSize(),
            },
            PS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: ps.GetBufferPointer(),
                BytecodeLength: ps.GetBufferSize(),
            },
            BlendState: blend,
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 1,
            RTVFormats: formats,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let pso = device.CreateGraphicsPipelineState(&desc)?;
        Ok(Pipeline { root, pso, format })
    }
}

/// The menu's texture (both halves), its view and the uploads that fill it.
struct Picture {
    texture: ID3D12Resource,
    /// The one view of the texture, in a heap of its own: a present sent
    /// ahead keeps the heap, so a new picture's view never lands under a
    /// list that has not run.
    view: ID3D12DescriptorHeap,
    /// The texture is in the copy-destination state (else pixel-shader resource).
    writable: bool,
    width: u32,
    height: u32,
    pitch: u32,
    uploads: Vec<(ID3D12Resource, *mut u8)>,
    turn: usize,
}

fn upload(device: &ID3D12Device, size: u64) -> Option<(ID3D12Resource, *mut u8)> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_UPLOAD,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    let mut at = std::ptr::null_mut();
    // SAFETY: plain creation of an upload buffer, mapped for good.
    unsafe {
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &mut buffer,
            )
            .ok()?;
        let buffer = buffer?;
        buffer.Map(0, None, Some(&mut at)).ok()?;
        Some((buffer, at.cast()))
    }
}

impl Picture {
    fn new(device: &ID3D12Device, width: u32, height: u32) -> Option<Picture> {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(2 * width),
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            ..Default::default()
        };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a device-local texture, a heap of one
        // view and that view.
        let (texture, view) = unsafe {
            device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut texture,
                )
                .ok()?;
            let texture = texture?;
            let view: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .ok()?;
            device.CreateShaderResourceView(
                &texture,
                None,
                view.GetCPUDescriptorHandleForHeapStart(),
            );
            (texture, view)
        };
        let pitch = (2 * width * 4).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
        let size = u64::from(pitch) * u64::from(height);
        let uploads = (0..UPLOADS)
            .map(|_| upload(device, size))
            .collect::<Option<Vec<_>>>()?;
        Some(Picture {
            texture,
            view,
            writable: true,
            width,
            height,
            pitch,
            uploads,
            turn: 0,
        })
    }
}

/// The trainer menu's overlay of a presenter.
pub(super) struct Overlay {
    pipeline: Option<Pipeline>,
    picture: Option<Picture>,
    /// The version of the menu's picture in the texture.
    shown: u64,
    /// Where the band is now, in the picture's pixels, and the page, scroll
    /// and depth it was on.
    band: f32,
    place: (usize, usize, usize),
    last: Option<Instant>,
    failed: bool,
}

// SAFETY: free-threaded D3D12 objects; mapped memory only written under the presenter's lock.
unsafe impl Send for Overlay {}

impl Overlay {
    /// The overlay of a presenter whose picture is `height` lines high. The
    /// menu's thread is started here (not with `lucias_menu=0`) and told
    /// what this renderer does for it, so that a present has nothing to
    /// look after while the menu is closed.
    pub(super) fn new(height: u32) -> Overlay {
        provide();
        lucias_menu::set_height(height);
        // The Lua mods first: the menu then has its Mods page from the start.

        lucias_menu::start();
        Overlay::idle()
    }

    pub(super) fn idle() -> Overlay {
        Overlay {
            pipeline: None,
            picture: None,
            shown: 0,
            band: 0.0,
            place: (usize::MAX, 0, 0),
            last: None,
            failed: false,
        }
    }

    /// Records the menu onto `back` (a swap chain buffer of that size and
    /// format, in the copy-destination state, left in it). Called while
    /// `lucias_menu::work()` says the menu is open.
    pub(super) fn draw(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
    ) -> Vec<IUnknown> {
        if self.failed {
            return Vec::new();
        }
        let Some(frame) = lucias_menu::frame(height) else {
            return Vec::new();
        };
        self.draw_frame(host, list, back, (width, height), format, frame, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_frame(
        &mut self,
        host: &Host,
        list: &ID3D12GraphicsCommandList,
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
        frame: lucias_menu::Frame,
        is_menu: bool,
    ) -> Vec<IUnknown> {
        let under = {
            let _ = is_menu;
            0
        };
        let target = host.rtv(0, Some(back), None);
        let mut kept = Vec::new();
        let drawn = self.record(
            &host.device,
            list,
            &mut |object| kept.push(object.clone()),
            (back, target),
            (width, height),
            format,
            under,
            &frame,
        );
        if let Err(e) = drawn {
            tracing::warn!(error = %e, "the trainer menu could not be drawn; it stays off");
            self.failed = true;
            return Vec::new();
        }
        kept
    }

    /// Records the menu onto `back` through its view `target`, the menu's
    /// top no higher than `under` lines down; `keep` holds what the list
    /// uses until it has run.
    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        device: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        keep: &mut dyn FnMut(&IUnknown),
        (back, target): (&ID3D12Resource, D3D12_CPU_DESCRIPTOR_HANDLE),
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
        under: u32,
        frame: &lucias_menu::Frame,
    ) -> windows::core::Result<()> {
        let layers = &frame.layers;
        if self.pipeline.as_ref().is_none_or(|p| p.format != format) {
            self.pipeline = Some(pipeline(device, format)?);
        }
        let fits = |p: &Picture| p.width == layers.width && p.height == layers.height;
        if self.picture.as_ref().is_none_or(|p| !fits(p)) {
            // (Lists that drew the old one keep it until they have run.)
            self.picture = Picture::new(device, layers.width, layers.height);
            self.shown = 0;
        }
        let Some(picture) = self.picture.as_mut() else {
            return Err(windows::core::Error::empty());
        };
        let Some(pipeline) = self.pipeline.as_ref() else {
            return Err(windows::core::Error::empty());
        };
        keep(&picture.texture.cast()?);
        keep(&picture.view.cast()?);
        keep(&pipeline.root.cast()?);
        keep(&pipeline.pso.cast()?);

        // The band: snapped on a new page, scroll or a reopened menu, else sliding.
        let now = Instant::now();
        let to = layers.band_top() as f32;
        let place = (layers.page, layers.scroll, layers.depth);
        match self.last.map(|last| (now - last).as_secs_f32()) {
            Some(dt) if place == self.place && dt < AWAY => {
                self.band += (to - self.band) * (1.0 - (-dt.min(0.1) * 28.0).exp());
                if (to - self.band).abs() < 0.5 {
                    self.band = to;
                }
            }
            _ => self.band = to,
        }
        self.place = place;
        self.last = Some(now);

        // SAFETY: an open list; live resources; uploads written only here,
        // the oldest of `UPLOADS` (the card read it presents ago).
        unsafe {
            let mut before = vec![transition(
                back,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            )];
            if self.shown != frame.version {
                picture.turn = (picture.turn + 1) % UPLOADS;
                let (buffer, at) = &picture.uploads[picture.turn];
                keep(&buffer.cast()?);
                let row = (2 * layers.width * 4) as usize;
                for y in 0..layers.height as usize {
                    std::ptr::copy_nonoverlapping(
                        layers.pixels.as_ptr().add(y * row),
                        at.add(y * picture.pitch as usize),
                        row,
                    );
                }
                if !picture.writable {
                    list.ResourceBarrier(&[transition(
                        &picture.texture,
                        D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                }
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(buffer),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                                Width: 2 * layers.width,
                                Height: layers.height,
                                Depth: 1,
                                RowPitch: picture.pitch,
                            },
                        },
                    },
                };
                let into = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&picture.texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: 0,
                    },
                };
                list.CopyTextureRegion(&into, 0, 0, 0, &from, None);
                picture.writable = true;
                self.shown = frame.version;
            }
            if picture.writable {
                before.push(transition(
                    &picture.texture,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                ));
                picture.writable = false;
            }
            list.ResourceBarrier(&before);
            let top = (TOP * layers.scale).round();
            let top = if under == 0 {
                top
            } else {
                top.max(under as f32 + (UNDER_PANEL * layers.scale).round())
            };
            let origin = match frame.origin {
                // A drawing of the mods' stands where it says.
                Some((x, y)) => (x as f32, y as f32),
                None => (
                    (width as f32 - layers.width as f32 - (LEFT * layers.scale).round()).max(0.0),
                    top,
                ),
            };
            let band = if layers.rows == 0 {
                (-1.0, -1.0)
            } else {
                (self.band, self.band + layers.row_height as f32)
            };
            let constants: [f32; 8] = [
                width as f32,
                height as f32,
                origin.0,
                origin.1,
                layers.width as f32,
                layers.height as f32,
                band.0,
                band.1,
            ];
            list.SetGraphicsRootSignature(&pipeline.root);
            list.SetPipelineState(&pipeline.pso);
            list.SetDescriptorHeaps(&[Some(picture.view.clone())]);
            list.SetGraphicsRootDescriptorTable(
                1,
                picture.view.GetGPUDescriptorHandleForHeapStart(),
            );
            list.SetGraphicsRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            }]);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            list.OMSetRenderTargets(1, Some(&target), false, None);
            list.DrawInstanced(4, 1, 0, 0);
            list.ResourceBarrier(&[transition(
                back,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )]);
        }
        Ok(())
    }
}

/// Tells the F4 menu what this renderer does for it (once).
fn provide() {
    lucias_menu::knobs::PANEL.provide(
        || crate::overlay::perf::size() != crate::overlay::perf::Size::Off,
        |on| {
            crate::overlay::perf::set_size(if on {
                crate::overlay::perf::Size::Medium
            } else {
                crate::overlay::perf::Size::Off
            });
            Ok(())
        },
    );
}

static GLOBAL: std::sync::Mutex<Option<Overlay>> = std::sync::Mutex::new(None);

/// Starts the F4 mod menu thread for a swap chain of `height` pixels.
pub(crate) fn start(height: u32) {
    let mut g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(Overlay::new(height));
    } else {
        lucias_menu::set_height(height);
    }
}

/// D3D12 COM references kept alive until the recording list finishes.
pub(crate) struct Kept(pub(crate) Vec<IUnknown>);
// SAFETY: D3D12 COM objects are free-threaded and safe to drop on any thread.
unsafe impl Send for Kept {}

/// Draws the F4 mod menu onto `back` (in `COPY_DEST` state, left in `COPY_DEST`).
pub(crate) fn draw_global(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: (u32, u32),
    format: DXGI_FORMAT,
) -> Option<Kept> {
    let mut g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let overlay = g.get_or_insert_with(|| Overlay::new(size.1));
    let v = overlay.draw(host, list, back, size, format);
    (!v.is_empty()).then_some(Kept(v))
}