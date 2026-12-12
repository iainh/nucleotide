use super::*;
use gpui::{
    AtlasKey, AtlasTile, ContentMask, Corners, FontId, GlyphId, GpuContentMask, Hsla,
    MonochromeSprite, PaintedPath, PlatformHeadlessRenderer, PolychromeSprite, Quad,
    RenderGlyphParams, Shadow, SubpixelSprite, TransformationMatrix, Underline, point, px, size,
};
use std::borrow::Cow;

const SIDE: i32 = 64;

fn device_size() -> Size<DevicePixels> {
    size(DevicePixels(SIDE), DevicePixels(SIDE))
}

fn full_bounds() -> Bounds<ScaledPixels> {
    Bounds::new(point(px(0.), px(0.)), size(px(64.), px(64.))).scale(1.)
}

/// A 48 px square at (8, 8) with 16 px corners, behind 64 copies of a clip
/// that covers everything. The restrictive clip is past any fixed loop depth,
/// and repeating it checks that coverage isn't multiplied per clip.
fn deep_mask() -> ContentMask<ScaledPixels> {
    let benign = ContentMask::rounded(
        Bounds::new(point(px(0.), px(0.)), size(px(64.), px(64.))),
        Corners::all(px(1.)),
    );
    let rounded = ContentMask::rounded(
        Bounds::new(point(px(8.), px(8.)), size(px(48.), px(48.))),
        Corners::all(px(16.)),
    );
    let mut clips = vec![benign.rounded_clips[0]; 64];
    clips.extend([rounded.rounded_clips[0]; 2]);
    ContentMask {
        bounds: rounded.bounds,
        rounded_clips: clips.into(),
    }
    .scale(1.)
}

fn glyph_tile(renderer: &WgpuHeadlessRenderer, subpixel: bool, emoji: bool) -> AtlasTile {
    let key: AtlasKey = RenderGlyphParams {
        font_id: FontId(0),
        glyph_id: GlyphId(u32::from(subpixel) + 2 * u32::from(emoji)),
        font_size: px(64.),
        display_id: None,
        text_rendering_generation: 0,
        subpixel_variant: point(0, 0),
        scale_factor: 1.,
        is_emoji: emoji,
        subpixel_rendering: subpixel,
        dilation: 0,
    }
    .into();
    let bytes_per_pixel = if subpixel || emoji { 4 } else { 1 };
    renderer
        .sprite_atlas()
        .get_or_insert_with(key, &mut || {
            // Opaque red in BGRA for color tiles, full coverage otherwise.
            let pixel: &[u8] = if emoji { &[0, 0, 255, 255] } else { &[255; 4] };
            let bytes = pixel[..bytes_per_pixel].repeat((SIDE * SIDE) as usize);
            Ok(Some((device_size(), Cow::Owned(bytes))))
        })
        .unwrap()
        .unwrap()
}

fn insert(
    renderer: &WgpuHeadlessRenderer,
    scene: &mut Scene,
    kind: &str,
    content_mask: GpuContentMask<ScaledPixels>,
) {
    let red: Hsla = gpui::red();
    let bounds = full_bounds();
    match kind {
        // An opaque rectangle, which the opaque pre-pass would otherwise draw.
        "quad" => scene.insert_primitive(Quad {
            bounds,
            content_mask,
            background: red.into(),
            ..Quad::default()
        }),
        "path" => {
            let mut path = gpui::PathBuilder::fill();
            path.move_to(point(px(0.), px(0.)));
            path.line_to(point(px(64.), px(0.)));
            path.line_to(point(px(64.), px(64.)));
            path.line_to(point(px(0.), px(64.)));
            path.close();
            scene.insert_primitive(PaintedPath::new(
                path.build().unwrap(),
                1.,
                content_mask,
                red.into(),
            ));
        }
        "shadow" => scene.insert_primitive(Shadow {
            order: 0,
            blur_radius: ScaledPixels(0.),
            bounds,
            corner_radii: Corners::default(),
            content_mask,
            color: red,
            shape_bounds: bounds,
            shape_corner_radii: Corners::default(),
            inset: false.into(),
            pad: 0,
        }),
        "underline" => scene.insert_primitive(Underline {
            order: 0,
            wave_thickness: ScaledPixels(64.),
            bounds,
            content_mask,
            color: red,
            thickness: ScaledPixels(64.),
            wavy: false.into(),
        }),
        "monochrome" => scene.insert_primitive(MonochromeSprite {
            order: 0,
            animation: Default::default(),
            tile: glyph_tile(renderer, false, false),
            bounds,
            content_mask,
            color: red,
            transformation: TransformationMatrix::unit(),
        }),
        "subpixel" => scene.insert_primitive(SubpixelSprite {
            order: 0,
            pad: 0,
            tile: glyph_tile(renderer, true, false),
            bounds,
            content_mask,
            color: red,
            transformation: TransformationMatrix::unit(),
        }),
        "polychrome" => scene.insert_primitive(PolychromeSprite {
            order: 0,
            pad: 0,
            tile: glyph_tile(renderer, false, true),
            grayscale: false.into(),
            opacity: 1.,
            bounds,
            content_mask,
            corner_radii: Corners::default(),
        }),
        _ => unreachable!(),
    }
}

// Renders through the production pipelines. A software Vulkan adapter such as
// lavapipe is enough; without any adapter, the test fails rather than passing
// without drawing.
#[test]
fn rounded_clips_cover_every_primitive_and_survive_replay() {
    let mut renderer = WgpuHeadlessRenderer::new()
        .expect("rounded clip readback needs a wgpu adapter; software Vulkan is enough");
    let mut kinds = vec![
        "quad",
        "path",
        "shadow",
        "underline",
        "monochrome",
        "polychrome",
    ];
    if renderer.core.dual_source_blending {
        kinds.push("subpixel");
    }
    let mask = deep_mask();
    for kind in kinds {
        let mut scene = Scene::default();
        let content_mask = scene.register_content_mask(&mask);
        insert(&renderer, &mut scene, kind, content_mask);

        // Replay into a scene whose table already holds another clip, so the
        // primitive's clip range has to move.
        let mut replayed = Scene::default();
        replayed.register_content_mask(
            &ContentMask::rounded(
                Bounds::new(point(px(0.), px(0.)), size(px(2.), px(2.))),
                Corners::all(px(1.)),
            )
            .scale(1.),
        );
        replayed.replay(0..scene.len(), &scene);
        replayed.finish();
        assert_eq!(replayed.rounded_clips.len(), 1 + mask.rounded_clips.len());

        let image = renderer
            .render_scene_to_image(&replayed, device_size())
            .unwrap();
        for (x, y, expected) in [
            (9, 9, 0),
            (54, 54, 0),
            (2, 32, 0),
            (32, 32, 255),
            (8, 32, 255),
            (55, 32, 255),
            (32, 8, 255),
        ] {
            let red = image.get_pixel(x, y).0[0];
            assert!(
                red.abs_diff(expected) <= 2,
                "{kind} at ({x}, {y}): red is {red}, expected {expected}"
            );
        }
        // The center of pixel (12, 12) is about 0.26 px outside the arc, so it
        // is about a quarter covered. Multiplying the coverage of the
        // repeated clip would darken it to a sixteenth.
        let edge = image.get_pixel(12, 12).0[0];
        assert!((45..=80).contains(&edge), "{kind} edge coverage: {edge}");
    }
}

#[test]
fn overlapping_paths_keep_their_own_clips() {
    let mut renderer = WgpuHeadlessRenderer::new()
        .expect("rounded clip readback needs a wgpu adapter; software Vulkan is enough");
    let mut scene = Scene::default();
    for (x, radius, color) in [(8., 16., gpui::red()), (24., 12., gpui::blue())] {
        let mask = ContentMask::rounded(
            Bounds::new(point(px(x), px(8.)), size(px(32.), px(48.))),
            Corners::all(px(radius)),
        );
        let content_mask = scene.register_content_mask(&mask.scale(1.));
        let mut path = gpui::PathBuilder::fill();
        path.move_to(point(px(0.), px(0.)));
        path.line_to(point(px(64.), px(0.)));
        path.line_to(point(px(64.), px(64.)));
        path.line_to(point(px(0.), px(64.)));
        path.close();
        scene.insert_primitive(PaintedPath::new(
            path.build().unwrap(),
            1.,
            content_mask,
            color.into(),
        ));
    }
    scene.finish();
    let image = renderer
        .render_scene_to_image(&scene, device_size())
        .unwrap();
    for (x, y, expected) in [
        (9, 9, [0, 0, 0]),
        (20, 9, [255, 0, 0]),
        (25, 9, [255, 0, 0]),
        (40, 9, [0, 0, 255]),
        // Outside the blue clip's rounded corner, and right of the red clip.
        (50, 9, [0, 0, 38]),
        (32, 32, [0, 0, 255]),
        (54, 54, [0, 0, 0]),
    ] {
        let pixel = image.get_pixel(x, y).0;
        for channel in 0..3 {
            assert!(
                pixel[channel].abs_diff(expected[channel]) <= 2,
                "({x}, {y}) expected {expected:?}, got {pixel:?}"
            );
        }
    }
}

/// Runs the WebGL decoders on a GPU through a compute shader, checking that
/// each record's content mask and the clip table come back intact. The texture
/// transport is only chosen on GL adapters without storage buffers, so the
/// renderer can't be made to use it here.
#[test]
fn webgl_decoders_read_content_masks_and_clips() {
    use wgpu::util::DeviceExt;

    let (context, _) = WgpuContext::new_headless()
        .expect("decoder check needs a wgpu adapter; software Vulkan is enough");
    let device = &context.device;
    let queue = &context.queue;

    let mask = GpuContentMask {
        bounds: Bounds::new(point(px(1.), px(2.)), size(px(3.), px(4.))).scale(1.),
        clip_start: 5,
        clip_count: 6,
    };
    let clip = RoundedClip {
        bounds: Bounds::new(point(px(11.), px(12.)), size(px(13.), px(14.))).scale(1.),
        corner_radii: Corners {
            top_left: ScaledPixels(15.),
            top_right: ScaledPixels(16.),
            bottom_right: ScaledPixels(17.),
            bottom_left: ScaledPixels(18.),
        },
    };
    let blank_tile = AtlasTile {
        texture_id: gpui::AtlasTextureId {
            index: 0,
            kind: gpui::AtlasTextureKind::Monochrome,
        },
        tile_id: gpui::TileId(0),
        padding: 0,
        bounds: Bounds::default(),
    };
    let quad = Quad {
        content_mask: mask,
        border_widths: gpui::Edges {
            top: ScaledPixels(21.),
            right: ScaledPixels(22.),
            bottom: ScaledPixels(23.),
            left: ScaledPixels(24.),
        },
        pad: [25, 26],
        ..Quad::default()
    };
    let shadow = Shadow {
        order: 0,
        blur_radius: ScaledPixels(0.),
        bounds: Bounds::default(),
        corner_radii: Corners::default(),
        content_mask: mask,
        color: Hsla::default(),
        shape_bounds: Bounds::default(),
        shape_corner_radii: Corners::default(),
        inset: true.into(),
        pad: 27,
    };
    let underline = Underline {
        order: 0,
        wave_thickness: ScaledPixels(0.),
        bounds: Bounds::default(),
        content_mask: mask,
        color: Hsla::default(),
        thickness: ScaledPixels(0.),
        wavy: true.into(),
    };
    let mono = MonochromeSprite {
        order: 0,
        animation: Default::default(),
        tile: blank_tile,
        bounds: Bounds::default(),
        content_mask: mask,
        color: Hsla::default(),
        transformation: TransformationMatrix {
            rotation_scale: [[0., 0.], [0., 0.]],
            translation: [28., 29.],
        },
    };
    let poly = PolychromeSprite {
        order: 0,
        pad: 0,
        tile: blank_tile,
        grayscale: false.into(),
        opacity: 0.,
        bounds: Bounds::default(),
        content_mask: mask,
        corner_radii: Corners {
            bottom_left: ScaledPixels(30.),
            ..Corners::default()
        },
    };
    let paint = gpui::PathPaint {
        bounds: Bounds::default(),
        content_mask: mask,
        color: Hsla::default().into(),
        even_odd: true.into(),
        pad: 31,
    };

    // Lay the records out as the renderer does: each at a whole multiple of its
    // own size, which the decoders index by.
    let mut words: Vec<u32> = Vec::new();
    let mut place = |bytes: &[u8]| -> u32 {
        let stride = bytes.len() / 4;
        let start = words.len().next_multiple_of(stride);
        words.resize(start, 0);
        words.extend(bytemuck::cast_slice::<u8, u32>(bytes));
        (start / stride) as u32
    };
    // SAFETY: every record is a plain `repr(C)` struct without padding, as the
    // renderer's own uploads require.
    let quad_index =
        place(unsafe { WgpuRendererCore::instance_bytes(std::slice::from_ref(&quad)) });
    let shadow_index =
        place(unsafe { WgpuRendererCore::instance_bytes(std::slice::from_ref(&shadow)) });
    let underline_index =
        place(unsafe { WgpuRendererCore::instance_bytes(std::slice::from_ref(&underline)) });
    let mono_index =
        place(unsafe { WgpuRendererCore::instance_bytes(std::slice::from_ref(&mono)) });
    let poly_index =
        place(unsafe { WgpuRendererCore::instance_bytes(std::slice::from_ref(&poly)) });
    let paint_index =
        place(unsafe { WgpuRendererCore::instance_bytes(std::slice::from_ref(&paint)) });
    let clip_index =
        place(unsafe { WgpuRendererCore::instance_bytes(std::slice::from_ref(&clip)) });
    words.resize(words.len().next_multiple_of(4), 0);

    let texels = (words.len() / 4) as u32;
    // A narrow texture, so records wrap across rows.
    let width = 7;
    let height = texels.div_ceil(width);
    words.resize((width * height * 4) as usize, 0);
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        bytemuck::cast_slice(&words),
    );

    let globals = GlobalParams {
        viewport_size: [1., 1.],
        path_paint_base: paint_index,
        path_curve_base: 0,
        depth_scale: 0.,
        quad_count: 0,
        premultiplied_alpha: 0,
        rounded_clip_base: clip_index,
    };
    let globals_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::bytes_of(&globals),
        usage: wgpu::BufferUsages::UNIFORM,
    });

    let source = format!(
        r#"{WEBGL_SHADERS}
@group(2) @binding(5) var<storage, read_write> results: array<u32>;

fn write_mask(at: u32, mask: GpuContentMask) {{
    results[at] = bitcast<u32>(mask.bounds.origin.x);
    results[at + 1u] = bitcast<u32>(mask.bounds.origin.y);
    results[at + 2u] = bitcast<u32>(mask.bounds.size.x);
    results[at + 3u] = bitcast<u32>(mask.bounds.size.y);
    results[at + 4u] = mask.clip_start;
    results[at + 5u] = mask.clip_count;
}}

@compute @workgroup_size(1)
fn check_decoders() {{
    let quad = load_quad({quad_index}u);
    write_mask(0u, quad.content_mask);
    results[6] = bitcast<u32>(quad.border_widths.left);
    results[7] = quad.pad.y;
    let shadow = load_shadow({shadow_index}u);
    write_mask(8u, shadow.content_mask);
    results[14] = shadow.pad;
    let underline = load_underline({underline_index}u);
    write_mask(16u, underline.content_mask);
    results[22] = underline.wavy;
    let mono = load_mono_sprite({mono_index}u);
    write_mask(24u, mono.content_mask);
    results[30] = bitcast<u32>(mono.transformation.translation.y);
    let poly = load_poly_sprite({poly_index}u);
    write_mask(32u, poly.content_mask);
    results[38] = bitcast<u32>(poly.corner_radii.bottom_left);
    let paint = load_path_paint(0u);
    write_mask(40u, paint.content_mask);
    results[46] = paint.pad;
    let clip = load_rounded_clip(0u);
    results[48] = bitcast<u32>(clip.bounds.origin.x);
    results[49] = bitcast<u32>(clip.bounds.size.y);
    results[50] = bitcast<u32>(clip.corner_radii.top_left);
    results[51] = bitcast<u32>(clip.corner_radii.bottom_left);
}}
"#
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("webgl_decoder_check"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("check_decoders"),
        compilation_options: Default::default(),
        cache: None,
    });
    let result_size = 52 * 4;
    let results = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: result_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: result_size,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let view = texture.create_view(&Default::default());
    let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: globals_buffer.as_entire_binding(),
        }],
    });
    let instances_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(1),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    let results_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(2),
        entries: &[wgpu::BindGroupEntry {
            binding: 5,
            resource: results.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &globals_group, &[]);
        pass.set_bind_group(1, &instances_group, &[]);
        pass.set_bind_group(2, &results_group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&results, 0, &readback, 0, result_size);
    queue.submit([encoder.finish()]);
    let (sender, receiver) = std::sync::mpsc::channel();
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            sender.send(result).ok();
        });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    receiver.recv().unwrap().unwrap();
    let mapped = readback.slice(..).get_mapped_range().unwrap();
    let actual: &[u32] = bytemuck::cast_slice(&mapped);

    let f = |value: f32| value.to_bits();
    let mask_words = [f(1.), f(2.), f(3.), f(4.), 5, 6];
    let mut expected = vec![0u32; 52];
    for (at, extra) in [
        (0, [f(24.), 26]),
        (8, [27, 0]),
        (16, [1, 0]),
        (24, [f(29.), 0]),
        (32, [f(30.), 0]),
        (40, [31, 0]),
    ] {
        expected[at..at + 6].copy_from_slice(&mask_words);
        expected[at + 6..at + 8].copy_from_slice(&extra);
    }
    expected[48..52].copy_from_slice(&[f(11.), f(14.), f(15.), f(18.)]);
    assert_eq!(actual, &expected[..]);
}
