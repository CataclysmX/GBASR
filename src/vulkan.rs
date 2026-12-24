//! Drawing with the graphics card, as fine as the window: src/shaders/draw.comp does the work of `View`, and
//! show.frag that of screen.rs. Any error sends the player back to SDL2.
use crate::{flow::Drawing, frontend::Look, ppu::{H, SIZES}, screen::BLUR, smooth::{Moves, Plan, Scene}, stage::Model};
use ash::{khr, vk::{self, Handle}, Device, Entry, Instance};
use sdl2::video::Window;

type Res<T> = Result<T, String>;
fn text(e: impl std::fmt::Display) -> String { format!("Vulkan: {e}") }

/// Points per GBA pixel at most: beyond, the numbers of the affine backgrounds no longer fit in 32 bits.
const FINEST: f32 = 12.0;
const MAX_W: usize = 568;
/// Where flow.glsl keeps the movements, after the picture, and their size.
const FLOW: usize = MAX_W * H * 3 + MAX_W * H / 2 + 1 + 71 * 20 * 2;
const MOVES: usize = MAX_W * H * (FINEST * FINEST) as usize;
/// Size of the data sent for each picture, in words: enough for a picture of the processor, 5 times larger.
const DATA: usize = 1_600_000;
const LINE: usize = 80;
const VRAM: usize = H * LINE;
const FIELD: usize = VRAM + 0x18000 / 4;
const FREE: usize = FIELD + 76 * 22 * 2;
/// Size of the box of information.
pub(crate) const INFO: (usize, usize) = (168, 49);

struct Buffer { buffer: vk::Buffer, memory: vk::DeviceMemory, words: *mut u32, len: usize }

/// The window side; there is none in tests.
struct Screen {
    surfaces: khr::surface::Instance, surface: vk::SurfaceKHR, swaps: khr::swapchain::Device, swapchain: vk::SwapchainKHR,
    images: Vec<(vk::Image, vk::ImageView, vk::Semaphore)>, size: (u32, u32), vsync: bool,
}

pub(crate) struct Gpu {
    _entry: Entry, instance: Instance, physical: vk::PhysicalDevice, device: Device, queue: vk::Queue,
    pool: vk::CommandPool, flights: [Flight; 2], turn: usize,
    sets: vk::DescriptorPool, set_layout: vk::DescriptorSetLayout, layout: vk::PipelineLayout,
    draw: vk::Pipeline, between: vk::Pipeline, search: vk::Pipeline, show: vk::Pipeline, stage: vk::Pipeline, format: vk::Format,
    picture: Buffer, colors: Buffer, screen: Option<Screen>,
    trail: Buffer, trail_size: Option<(u32, u32)>, // what the last picture left, in a window of this size
    /// Time that the card took for its last picture, in milliseconds, and duration of its clock ticks.
    pub busy: f32, tick: f32,
    pair: u32, // the two pictures between which the movements are known
}

/// A picture on its way to the screen. There are two: one is prepared while the card still draws the other.
struct Flight { commands: vk::CommandBuffer, done: vk::Fence, set: vk::DescriptorSet, data: Buffer, ready: vk::Semaphore, times: vk::QueryPool, timed: bool }

/// What to show.
pub(crate) enum Source<'a> { Plan(Plan<'a>), Pixels(&'a [u16]), Stage(Model), Relief(Plan<'a>, Model) }

impl<'a> Source<'a> {
    /// The picture that this plan and the scene found by stage.rs make together.
    pub(crate) fn of(plan: Option<Plan<'a>>, model: Option<Model>) -> Option<Source<'a>> {
        match (plan, model) {
            (Some(p), Some(m)) if m.lights() => Some(Source::Relief(p, m)),
            (_, Some(m)) => Some(Source::Stage(m)),
            (p, None) => p.map(Source::Plan),
        }
    }
}

/// Constants of show.frag; `s` and `zoom` are also those of draw.comp.
#[repr(C)]
struct Show { width: i32, s: i32, source: i32, points: i32, filter: i32, info: i32, zoom: f32, left: f32, top: f32, keep: f32, across: i32, clouds: i32, deep: i32 }

/// The next free place in the data.
struct Writer<'a> { data: &'a mut [u32], at: usize }
impl Writer<'_> {
    fn put(&mut self, words: impl IntoIterator<Item = u32>) -> i32 {
        let start = self.at;
        for w in words { self.data[self.at] = w; self.at += 1 }
        start as i32
    }
    fn model(&mut self, m: &Model) -> i32 {
        let at = self.put(m.head);
        for part in [&m.terrain[..], &m.rest] { self.data[self.at..][..part.len()].copy_from_slice(part); self.at += part.len() }
        at
    }
    fn halves(&mut self, v: &[u16]) -> i32 { self.put(v.chunks(2).map(|c| c[0] as u32 | (*c.get(1).unwrap_or(&0) as u32) << 16)) }
    fn drawing(&mut self, d: &Drawing) -> i32 {
        let start = self.put(d.shift.map(|v| v as u32));
        self.put(d.from.iter().zip(&d.moves[..]).map(|(p, v)| *p as u32 | ((v.0 + 4) as u32) << 8 | ((v.1 + 4) as u32) << 12));
        start
    }
}

fn bytes(b: &[u8]) -> impl Iterator<Item = u32> + '_ { b.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())) }

/// Writes a frame as draw.comp reads it, and returns its constants.
fn pack(scene: &Scene, moves: &Moves, fb: &[u16], width: usize, s: usize, w: &mut Writer) -> [i32; 10] {
    let (e, s) = ((width as i32 - 240) / 2, s as i32);
    for (y, m) in moves.lines.iter().enumerate() {
        let pal = if moves.pal.is_some() { 0 } else { scene.pal_of[y] as u32 };
        let o = &mut w.data[y * LINE..][..LINE];
        for (o, v) in o.iter_mut().zip(m.regs.io) { *o = v as u32 }
        let rest = m.regs.affine.iter().flatten().chain(m.scroll.iter().flatten()).chain(m.step.iter().flatten()).chain(m.windows.iter().flatten());
        for (o, v) in o[44..].iter_mut().zip(rest) { *o = *v as u32 }
        o[72] = pal;
    }
    for (o, v) in w.data[VRAM..].iter_mut().zip(bytes(&scene.vram)) { *o = v }
    let (mut field, mut layers) = ((0, 0), -1);
    if let Some(f) = &scene.field {
        for (o, t) in w.data[FIELD..FREE].chunks_exact_mut(2).zip(&f.tiles) { (o[0], o[1]) = (t[0] as u32 | (t[1] as u32) << 16, t[2] as u32) }
        (field, layers) = (f.scroll, f.layers as i32);
    }
    w.at = FREE;
    let pals = match &moves.pal { Some(p) => std::slice::from_ref(p), None => &scene.pals[..] };
    let at_pal = w.put(pals.iter().flat_map(|p| bytes(p)));

    let mut objects: Vec<[i32; 16]> = Vec::new();
    for i in 0..128 {
        let [a0, a1, a2] = scene.sprite(i);
        let affine = a0 & 0x100 != 0;
        if (!affine && a0 & 0x200 != 0) || a0 >> 14 == 3 || a0 >> 10 & 3 == 3 { continue }
        let (w0, h) = SIZES[a0 as usize >> 14][a1 as usize >> 14];
        let (bw, bh) = if affine && a0 & 0x200 != 0 { (w0 * 2, h * 2) } else { (w0, h) };
        let top = if (a0 & 255) + bh > 256 { (a0 & 255) - 256 } else { a0 & 255 };
        let left = if a1 & 511 >= 240 + e { (a1 & 511) - 512 } else { a1 & 511 };
        let p = &moves.poses[i];
        let drawing = moves.drawings[0][i].as_ref();
        let ([ox, oy], w0, h, bw, bh) = drawing.map_or(([0; 2], w0, h, bw, bh), |d| (d.origin, d.w, d.height(), d.w, d.height()));
        if w0 * h == 0 { continue }
        let at = drawing.map_or(-1, |d| w.drawing(d));
        let m = p.matrix;
        objects.push([(left + ox) * s + p.shift[0], (top + oy) * s + p.shift[1], w0, h, bw, bh, a0, a1, a2, m[0], m[1], m[2], m[3], at, -1, 0]);
    }
    for (i, p) in scene.field.iter().flat_map(|f| &f.people).enumerate().filter(|(_, p)| !p.shown) {
        let at = match &moves.drawings[1][i] {
            Some(d) => w.drawing(d),
            None => w.drawing(&Drawing::still(p.pixels(), p.w)),
        };
        let colors = w.put(p.colors.map(|c| c as u32));
        let shift = moves.people[i];
        objects.push([p.x * s + shift[0], p.y * s + shift[1], p.w, p.h, p.w, p.h, 0, 0, 0, 0, 0, 0, 0, at, colors, 0]);
    }
    let at_obj = w.put(objects.iter().flatten().map(|v| *v as u32));
    // For each GBA line, where its list of objects starts
    let (mut starts, mut list) = (vec![0], Vec::new());
    for y in 0..H as i32 {
        list.extend((0..objects.len()).filter(|&i| { let o = &objects[i]; o[1] < (y + 1) * s && o[1] + o[5] * s > y * s }).map(|i| i as u32));
        starts.push(list.len() as u32);
    }
    let at_list = w.put(starts.into_iter().chain(list));
    let at_glow = if scene.glow && width > 240 { w.halves(fb) } else { -1 };
    let at_tiles = moves.tiles.as_ref().map_or(-1, |t| {
        let list: Vec<i32> = t.list.iter().map(|m| {
            let start = w.put(m.shifts.iter().flatten().chain([&m.part]).map(|v| *v as u32));
            w.put(bytes(&m.next));
            w.put(m.moves.0.iter().map(|v| (v.0 + 4) as u32 | ((v.1 + 4) as u32) << 4));
            w.put(m.moves.1.iter().map(|m| *m as u32));
            start
        }).collect();
        w.put(t.at.iter().map(|i| i.map_or(-1, |i| list[i as usize]) as u32))
    });
    [width as i32, s, at_pal, at_obj, at_list, at_glow, field.0, field.1, layers, at_tiles]
}

impl Gpu {
    /// `window` must have been created for Vulkan, and live longer. Without a window, pictures can only be read back.
    pub(crate) fn new(window: Option<&Window>) -> Res<Gpu> {
        // SAFETY: plain use of the API; what is created here lives until `drop`, after the last use by the card.
        // shortcut: what an error in the middle leaves behind is not released, as it happens once at most.
        unsafe {
            let entry = Entry::load().map_err(text)?;
            let names: Vec<std::ffi::CString> = window.map_or(Ok(Vec::new()), |w| w.vulkan_instance_extensions())?
                .into_iter().map(|n| std::ffi::CString::new(n).unwrap()).collect();
            let names: Vec<_> = names.iter().map(|n| n.as_ptr()).collect();
            let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
            let instance = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app).enabled_extension_names(&names), None).map_err(text)?;
            let surface = match window {
                Some(w) => Some((khr::surface::Instance::new(&entry, &instance), vk::SurfaceKHR::from_raw(w.vulkan_create_surface(instance.handle().as_raw() as _)? as _))),
                None => None,
            };
            let mut best: Option<(u32, vk::PhysicalDevice, u32)> = None;
            for p in instance.enumerate_physical_devices().map_err(text)? {
                let about = instance.get_physical_device_properties(p);
                if about.api_version < vk::API_VERSION_1_3 { continue }
                let family = instance.get_physical_device_queue_family_properties(p).iter().enumerate().position(|(i, f)| {
                    f.queue_flags.contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
                        && surface.as_ref().is_none_or(|(k, s)| k.get_physical_device_surface_support(p, i as u32, *s).unwrap_or(false))
                });
                let Some(family) = family else { continue };
                let rank = match about.device_type { vk::PhysicalDeviceType::DISCRETE_GPU => 3, vk::PhysicalDeviceType::INTEGRATED_GPU => 2, vk::PhysicalDeviceType::CPU => 0, _ => 1 };
                if best.is_none_or(|(r, ..)| rank > r) { best = Some((rank, p, family as u32)) }
            }
            // A processor that pretends to be a card would be slower than our own drawing
            let (_, physical, family) = best.filter(|b| b.0 > 0).ok_or("Vulkan: no graphics card with Vulkan 1.3")?;
            let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&[1.0])];
            let mut modern = vk::PhysicalDeviceVulkan13Features::default().dynamic_rendering(true).synchronization2(true);
            let writes = vk::PhysicalDeviceFeatures::default().fragment_stores_and_atomics(true); // for the trail
            let extensions = if window.is_some() { vec![khr::swapchain::NAME.as_ptr()] } else { Vec::new() };
            let device = instance.create_device(physical, &vk::DeviceCreateInfo::default().queue_create_infos(&queues).enabled_features(&writes)
                .enabled_extension_names(&extensions).push_next(&mut modern), None).map_err(text)?;
            let queue = device.get_device_queue(family, 0);

            let mut format = vk::Format::R8G8B8A8_UNORM;
            if let Some((k, s)) = &surface {
                let all = k.get_physical_device_surface_formats(physical, *s).map_err(text)?;
                format = all.iter().map(|f| f.format).find(|f| matches!(*f, vk::Format::B8G8R8A8_UNORM | vk::Format::R8G8B8A8_UNORM))
                    .ok_or("Vulkan: no usable color format")?;
            }
            let pool = device.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family)
                .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None).map_err(text)?;
            let commands = device.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(2)).map_err(text)?;

            let both = vk::ShaderStageFlags::COMPUTE | vk::ShaderStageFlags::FRAGMENT;
            let bindings: [_; 4] = std::array::from_fn(|i| vk::DescriptorSetLayoutBinding::default().binding(i as u32)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER).descriptor_count(1).stage_flags(both));
            let set_layout = device.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None).map_err(text)?;
            let sizes = [vk::DescriptorPoolSize { ty: vk::DescriptorType::STORAGE_BUFFER, descriptor_count: 8 }];
            let sets = device.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(2).pool_sizes(&sizes), None).map_err(text)?;
            let layouts = [set_layout];
            let both_sets = device.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(sets).set_layouts(&[set_layout; 2])).map_err(text)?;
            let push = [vk::PushConstantRange { stage_flags: both, offset: 0, size: std::mem::size_of::<Show>() as u32 }];
            let layout = device.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts).push_constant_ranges(&push), None).map_err(text)?;
            let module = |code: &[u8]| {
                let words = ash::util::read_spv(&mut std::io::Cursor::new(code)).map_err(text)?;
                device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None).map_err(text)
            };
            let modules = [module(include_bytes!("shaders/draw.comp.spv"))?, module(include_bytes!("shaders/show.vert.spv"))?, module(include_bytes!("shaders/show.frag.spv"))?,
                module(include_bytes!("shaders/flow.comp.spv"))?, module(include_bytes!("shaders/search.comp.spv"))?, module(include_bytes!("shaders/stage.frag.spv"))?];
            let stage = |i: usize, stage| vk::PipelineShaderStageCreateInfo::default().stage(stage).module(modules[i]).name(c"main");
            let compute = [0, 3, 4].map(|i| vk::ComputePipelineCreateInfo::default().layout(layout).stage(stage(i, vk::ShaderStageFlags::COMPUTE)));
            let compute = device.create_compute_pipelines(vk::PipelineCache::null(), &compute, None).map_err(|e| text(e.1))?;
            let (draw, between, search) = (compute[0], compute[1], compute[2]);
            let formats = [format];
            let mask = [vk::PipelineColorBlendAttachmentState::default().color_write_mask(vk::ColorComponentFlags::RGBA)];
            let last = |i: usize| -> Res<vk::Pipeline> {
            let mut target = vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
            let stages = [stage(1, vk::ShaderStageFlags::VERTEX), stage(i, vk::ShaderStageFlags::FRAGMENT)];
            Ok(device.create_graphics_pipelines(vk::PipelineCache::null(), &[vk::GraphicsPipelineCreateInfo::default().layout(layout).stages(&stages)
                .vertex_input_state(&vk::PipelineVertexInputStateCreateInfo::default())
                .input_assembly_state(&vk::PipelineInputAssemblyStateCreateInfo::default().topology(vk::PrimitiveTopology::TRIANGLE_LIST))
                .viewport_state(&vk::PipelineViewportStateCreateInfo::default().viewport_count(1).scissor_count(1))
                .rasterization_state(&vk::PipelineRasterizationStateCreateInfo::default().line_width(1.0))
                .multisample_state(&vk::PipelineMultisampleStateCreateInfo::default().rasterization_samples(vk::SampleCountFlags::TYPE_1))
                .color_blend_state(&vk::PipelineColorBlendStateCreateInfo::default().attachments(&mask))
                .dynamic_state(&vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&[vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR]))
                .push_next(&mut target)], None).map_err(|e| text(e.1))?[0])
            };
            let (show, scenery) = (last(2)?, last(5)?);
            for m in modules { device.destroy_shader_module(m, None) }

            let types = instance.get_physical_device_memory_properties(physical);
            let buffer = |len: usize, wanted: &[vk::MemoryPropertyFlags]| buffer(&device, &types, len, wanted);
            const CPU: vk::MemoryPropertyFlags = vk::MemoryPropertyFlags::from_raw(vk::MemoryPropertyFlags::HOST_VISIBLE.as_raw() | vk::MemoryPropertyFlags::HOST_COHERENT.as_raw());
            const CARD: vk::MemoryPropertyFlags = vk::MemoryPropertyFlags::DEVICE_LOCAL;
            let colors = buffer(0x8000, &[CPU | CARD, CPU])?;
            let read = [CPU | vk::MemoryPropertyFlags::HOST_CACHED, CPU];
            let picture = buffer(MOVES + FLOW, if window.is_some() { &[CARD, CARD] } else { &read })?;
            let trail = buffer(1, &[CARD, CARD])?;
            let flight = |i: usize| -> Res<Flight> {
            let (set, data) = (both_sets[i], buffer(DATA, &[CPU | CARD, CPU])?);
            let infos = [&data, &picture, &colors, &trail].map(|b| [vk::DescriptorBufferInfo { buffer: b.buffer, offset: 0, range: vk::WHOLE_SIZE }]);
            let writes: [_; 4] = std::array::from_fn(|i| vk::WriteDescriptorSet::default().dst_set(set).dst_binding(i as u32)
                .descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&infos[i]));
            device.update_descriptor_sets(&writes, &[]);
            let done = device.create_fence(&vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED), None).map_err(text)?;
            Ok(Flight { commands: commands[i], done, set, data, ready: device.create_semaphore(&Default::default(), None).map_err(text)?,
                times: device.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2), None).map_err(text)?, timed: false })
            };
            let flights = [flight(0)?, flight(1)?];
            // 0 when the card has no clock
            let ticks = instance.get_physical_device_queue_family_properties(physical)[family as usize].timestamp_valid_bits > 0;
            let instance_tick = if ticks { instance.get_physical_device_properties(physical).limits.timestamp_period } else { 0.0 };

            let screen = match surface {
                Some((surfaces, surface)) => Some(Screen {
                    surfaces, surface, swaps: khr::swapchain::Device::new(&instance, &device), swapchain: vk::SwapchainKHR::null(), images: Vec::new(),
                    size: (0, 0), vsync: false,
                }),
                None => None,
            };
            Ok(Gpu { _entry: entry, instance, physical, device, queue, pool, flights, turn: 0, sets, set_layout, layout, draw, between, search, show, stage: scenery, trail, trail_size: None, busy: 0.0, tick: instance_tick, pair: 0, format, picture, colors, screen })
        }
    }

    /// Points per GBA pixel. Fewer under the blur, which hides them: it reads all those around each window pixel.
    pub(crate) fn fineness(zoom: f32, filter: usize) -> usize { zoom.ceil().clamp(1.0, if filter == BLUR { 4.0 } else { FINEST }) as usize }

    pub(crate) fn set_colors(&mut self, colors: &[u32]) -> Res<()> {
        // SAFETY: waits for the card, then writes in mapped memory of that size
        unsafe {
            self.device.wait_for_fences(&self.flights.each_ref().map(|f| f.done), true, u64::MAX).map_err(text)?;
            std::slice::from_raw_parts_mut(self.colors.words, self.colors.len).copy_from_slice(colors);
        }
        Ok(())
    }

    /// Draws in the window. Waits for the display with `vsync`.
    pub(crate) fn present(&mut self, window: &Window, source: Source, width: usize, look: &Look, info: Option<&[u16]>, vsync: bool) -> Res<()> {
        let size = window.vulkan_drawable_size();
        if size.0 == 0 || size.1 == 0 { return Ok(()) }
        self.turn ^= 1;
        let Flight { commands, done, ready, .. } = self.flights[self.turn];
        // SAFETY: the fence tells that the card no longer uses what is changed here
        unsafe {
            self.device.wait_for_fences(&[done], true, u64::MAX).map_err(text)?;
            let (times, timed) = (self.flights[self.turn].times, self.flights[self.turn].timed);
            let mut t = [0u64; 2];
            if timed && self.device.get_query_pool_results(times, 0, &mut t, vk::QueryResultFlags::TYPE_64).is_ok() { self.busy = t[1].saturating_sub(t[0]) as f32 * self.tick / 1e6 }
            let screen = self.screen.as_ref().expect("window");
            if screen.size != size || screen.vsync != vsync { self.resize(size, vsync)? }
            let mut tries = 0;
            let index = loop {
                let screen = self.screen.as_ref().unwrap();
                match screen.swaps.acquire_next_image(screen.swapchain, u64::MAX, ready, vk::Fence::null()) {
                    Ok((i, _)) => break i,
                    Err(vk::Result::ERROR_OUT_OF_DATE_KHR) if tries < 3 => { tries += 1; self.resize(size, vsync)? }
                    Err(e) => return Err(text(e)),
                }
            };
            let screen = self.screen.as_ref().unwrap();
            let (image, view, shown) = screen.images[index as usize];
            let size = screen.size;
            self.record(source, width, look, info, image, view, size, vk::ImageLayout::PRESENT_SRC_KHR, |_| ())?;
            let screen = self.screen.as_ref().unwrap();
            let (ready, commands, shown, swapchains) = ([ready], [commands], [shown], [screen.swapchain]);
            self.device.reset_fences(&[done]).map_err(text)?;
            self.device.queue_submit(self.queue, &[vk::SubmitInfo::default().wait_semaphores(&ready).wait_dst_stage_mask(&[vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT])
                .command_buffers(&commands).signal_semaphores(&shown)], done).map_err(text)?;
            match screen.swaps.queue_present(self.queue, &vk::PresentInfoKHR::default().wait_semaphores(&shown).swapchains(&swapchains).image_indices(&[index])) {
                Ok(_) => Ok(()),
                Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => { self.screen.as_mut().unwrap().size = (0, 0); Ok(()) }
                Err(e) => Err(text(e)),
            }
        }
    }

    /// For tests: the points drawn by the card, then the RGBA picture of a window of that size.
    pub(crate) fn read(&mut self, source: Source, width: usize, look: &Look, info: Option<&[u16]>, size: (u32, u32)) -> Res<(Vec<u16>, Vec<u8>)> {
        // SAFETY: as above; everything created here is released at the end, once the card is done
        unsafe {
            let d = self.device.clone();
            let types = self.instance.get_physical_device_memory_properties(self.physical);
            let image = d.create_image(&vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D).format(self.format).extent(vk::Extent3D { width: size.0, height: size.1, depth: 1 })
                .mip_levels(1).array_layers(1).samples(vk::SampleCountFlags::TYPE_1).usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC), None).map_err(text)?;
            let memory = allocate(&d, &types, d.get_image_memory_requirements(image), &[vk::MemoryPropertyFlags::DEVICE_LOCAL])?;
            d.bind_image_memory(image, memory, 0).map_err(text)?;
            let view = view(&d, image, self.format)?;
            let out = buffer(&d, &types, (size.0 * size.1) as usize, &[vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT])?;
            let copy = |c: vk::CommandBuffer| d.cmd_copy_image_to_buffer(c, image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, out.buffer, &[vk::BufferImageCopy::default()
                .image_subresource(vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 })
                .image_extent(vk::Extent3D { width: size.0, height: size.1, depth: 1 })]);
            let s = self.record(source, width, look, info, image, view, size, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, copy)?;
            let Flight { commands, done, .. } = self.flights[self.turn];
            d.reset_fences(&[done]).map_err(text)?;
            d.queue_submit(self.queue, &[vk::SubmitInfo::default().command_buffers(&[commands])], done).map_err(text)?;
            d.wait_for_fences(&[done], true, u64::MAX).map_err(text)?;
            let mut t = [0u64; 2];
            if self.tick > 0.0 && d.get_query_pool_results(self.flights[self.turn].times, 0, &mut t, vk::QueryResultFlags::TYPE_64).is_ok() { self.busy = t[1].saturating_sub(t[0]) as f32 * self.tick / 1e6 }
            let points = std::slice::from_raw_parts(self.picture.words, width * H * s * s).iter().map(|c| *c as u16).collect();
            let shot = std::slice::from_raw_parts(out.words as *const u8, out.len * 4).to_vec();
            d.destroy_image_view(view, None);
            d.destroy_image(image, None);
            d.free_memory(memory, None);
            out.destroy(&d);
            Ok((points, shot))
        }
    }

    /// Sends the data and writes the commands. Returns the points per GBA pixel.
    ///
    /// Room for what the screen still shows. SAFETY: waits for the card before it replaces the old one.
    unsafe fn make_trail(&mut self, size: (u32, u32)) -> Res<()> {
        let (d, len) = (&self.device, (size.0 * size.1) as usize);
        if self.trail.len < len {
            d.device_wait_idle().map_err(text)?;
            let types = self.instance.get_physical_device_memory_properties(self.physical);
            let new = buffer(d, &types, len, &[vk::MemoryPropertyFlags::DEVICE_LOCAL])?;
            std::mem::replace(&mut self.trail, new).destroy(d);
            let info = [vk::DescriptorBufferInfo { buffer: self.trail.buffer, offset: 0, range: vk::WHOLE_SIZE }];
            for f in &self.flights {
                d.update_descriptor_sets(&[vk::WriteDescriptorSet::default().dst_set(f.set).dst_binding(3).descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&info)], &[]);
            }
        }
        self.trail_size = Some(size);
        Ok(())
    }

    /// SAFETY: the card must be done with the previous picture.
    #[allow(clippy::too_many_arguments)]
    unsafe fn record(&mut self, source: Source, width: usize, look: &Look, info: Option<&[u16]>, image: vk::Image, view: vk::ImageView, size: (u32, u32), after: vk::ImageLayout, then: impl FnOnce(vk::CommandBuffer)) -> Res<usize> {
        let keep = match look.trail {
            Some(k) if self.trail_size == Some(size) => k,
            Some(_) => { self.make_trail(size)?; 0.0 }
            None => { self.trail_size = None; -1.0 }
        };
        let Flight { commands: c, set, ref data, times, .. } = self.flights[self.turn];
        let d = &self.device;
        let mut w = Writer { data: std::slice::from_raw_parts_mut(data.words, data.len), at: 0 };
        let fine = Self::fineness(look.zoom, look.filter);
        let (mut draw, mut between, mut pixels, mut points, mut deep) = (None, None, -1, fine, -1);
        match &source {
            Source::Plan(Plan::Scene { scene, moves, fb }) => draw = Some(pack(scene, moves, fb, width, fine, &mut w)),
            Source::Plan(Plan::Between { pair, a, b, t }) => {
                between = Some((*pair, [width as i32, fine as i32, w.halves(a), w.halves(b), MOVES as i32, 0, t.to_bits() as i32, 0, 0, 0]));
            }
            Source::Relief(Plan::Scene { scene, moves, fb }, m) => {
                draw = Some(pack(scene, moves, fb, width, fine, &mut w));
                deep = w.model(m);
            }
            Source::Relief(..) => return Err("Vulkan: relief without a scene".into()),
            Source::Stage(m) => (pixels, points) = (w.model(m), 1),
            Source::Plan(Plan::Pixels(fb)) | Source::Pixels(fb) => (pixels, points) = (w.halves(fb), 1),
        }
        // Filters need points, except the blur: a plain picture is enlarged first
        let s = if points == 1 && look.filter != 0 && look.filter != BLUR { fine } else { points };
        let show = Show {
            width: width as i32, s: s as i32, source: pixels, points: points as i32, filter: look.filter as i32, info: info.map_or(-1, |i| w.halves(i)), zoom: look.zoom,
            left: ((size.0 as f32 - width as f32 * look.zoom) / 2.0).floor(), top: ((size.1 as f32 - H as f32 * look.zoom) / 2.0).floor(), keep, across: size.0 as i32, clouds: look.clouds as i32 | (!look.relief as i32) << 1, deep,
        };
        let both = vk::ShaderStageFlags::COMPUTE | vk::ShaderStageFlags::FRAGMENT;
        d.begin_command_buffer(c, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).map_err(text)?;
        if self.tick > 0.0 {
            d.cmd_reset_query_pool(c, times, 0, 2);
            d.cmd_write_timestamp2(c, vk::PipelineStageFlags2::TOP_OF_PIPE, times, 0);
        }
        for at in [vk::PipelineBindPoint::COMPUTE, vk::PipelineBindPoint::GRAPHICS] { d.cmd_bind_descriptor_sets(c, at, self.layout, 0, &[set], &[]) }
        use vk::{AccessFlags2 as Access, PipelineStageFlags2 as Stage};
        let wait = |from: (Stage, Access), to: (Stage, Access)| {
            let b = [vk::MemoryBarrier2::default().src_stage_mask(from.0).src_access_mask(from.1).dst_stage_mask(to.0).dst_access_mask(to.1)];
            d.cmd_pipeline_barrier2(c, &vk::DependencyInfo::default().memory_barriers(&b));
        };
        let written = (Stage::COMPUTE_SHADER, Access::SHADER_WRITE);
        let compute = |pipeline: vk::Pipeline, push: [i32; 10], (x, y): (usize, usize)| {
            d.cmd_bind_pipeline(c, vk::PipelineBindPoint::COMPUTE, pipeline);
            d.cmd_push_constants(c, self.layout, both, 0, &push.map(i32::to_ne_bytes).concat());
            d.cmd_dispatch(c, x as u32, y as u32, 1);
        };
        let squares = |s: usize| ((width * s).div_ceil(8), (H * s).div_ceil(8));
        // The other flight may still be showing the picture that this one replaces
        if draw.is_some() || between.is_some() { wait((Stage::FRAGMENT_SHADER | Stage::COMPUTE_SHADER, Access::SHADER_WRITE), (Stage::COMPUTE_SHADER, Access::SHADER_READ | Access::SHADER_WRITE)) }
        if keep > 0.0 { wait((Stage::FRAGMENT_SHADER, Access::SHADER_WRITE), (Stage::FRAGMENT_SHADER, Access::SHADER_READ | Access::SHADER_WRITE)) }
        if let Some(push) = draw { compute(self.draw, push, squares(fine)) }
        if let Some((pair, mut push)) = between {
            let next = || wait(written, (Stage::COMPUTE_SHADER, Access::SHADER_READ | Access::SHADER_WRITE));
            if self.pair != pair {
                let blocks = width.div_ceil(8) * (H / 8);
                for (pass, groups) in [(width / 2 * H).div_ceil(64), blocks, blocks.div_ceil(64), (width * H).div_ceil(64), (width * H).div_ceil(64)].into_iter().enumerate() {
                    push[5] = pass as i32;
                    compute(self.search, push, (groups, 1));
                    next();
                }
                push[5] = 0;
            }
            compute(self.between, push, squares(1));
            next();
            push[5] = 1;
            compute(self.between, push, squares(fine));
        }
        if draw.is_some() || between.is_some() { wait(written, (Stage::FRAGMENT_SHADER | Stage::HOST, Access::SHADER_READ | Access::HOST_READ)) }
        let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
        let output = (vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT, vk::AccessFlags2::COLOR_ATTACHMENT_WRITE);
        let turn = |from: vk::ImageLayout, to: vk::ImageLayout, next: (vk::PipelineStageFlags2, vk::AccessFlags2)| {
            let b = [vk::ImageMemoryBarrier2::default().image(image).subresource_range(range).old_layout(from).new_layout(to)
                .src_stage_mask(output.0).src_access_mask(output.1).dst_stage_mask(next.0).dst_access_mask(next.1)];
            d.cmd_pipeline_barrier2(c, &vk::DependencyInfo::default().image_memory_barriers(&b));
        };
        turn(vk::ImageLayout::UNDEFINED, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, output);
        let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width: size.0, height: size.1 } };
        let target = [vk::RenderingAttachmentInfo::default().image_view(view).image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::DONT_CARE).store_op(vk::AttachmentStoreOp::STORE)];
        d.cmd_begin_rendering(c, &vk::RenderingInfo::default().render_area(area).layer_count(1).color_attachments(&target));
        d.cmd_bind_pipeline(c, vk::PipelineBindPoint::GRAPHICS, if matches!(source, Source::Stage(_)) { self.stage } else { self.show });
        d.cmd_set_viewport(c, 0, &[vk::Viewport { x: 0.0, y: 0.0, width: size.0 as f32, height: size.1 as f32, min_depth: 0.0, max_depth: 1.0 }]);
        d.cmd_set_scissor(c, 0, &[area]);
        d.cmd_push_constants(c, self.layout, both, 0, std::slice::from_raw_parts(&show as *const Show as *const u8, std::mem::size_of::<Show>()));
        d.cmd_draw(c, 3, 1, 0, 0);
        d.cmd_end_rendering(c);
        let next = if after == vk::ImageLayout::TRANSFER_SRC_OPTIMAL { (vk::PipelineStageFlags2::COPY, vk::AccessFlags2::TRANSFER_READ) } else { (vk::PipelineStageFlags2::NONE, vk::AccessFlags2::NONE) };
        turn(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, after, next);
        then(c);
        if self.tick > 0.0 { d.cmd_write_timestamp2(c, vk::PipelineStageFlags2::ALL_COMMANDS, times, 1) }
        d.end_command_buffer(c).map_err(text)?;
        self.flights[self.turn].timed = self.tick > 0.0;
        if let Some((pair, _)) = between { self.pair = pair }
        Ok(points)
    }

    /// SAFETY: the card must be done with the previous picture.
    unsafe fn resize(&mut self, size: (u32, u32), vsync: bool) -> Res<()> {
        let d = &self.device;
        let s = self.screen.as_mut().expect("window");
        // The display may still hold a picture that the fence does not cover
        d.device_wait_idle().map_err(text)?;
        let limits = s.surfaces.get_physical_device_surface_capabilities(self.physical, s.surface).map_err(text)?;
        let (low, high) = (limits.min_image_extent, limits.max_image_extent);
        // Some systems leave the size to the program
        let extent = if limits.current_extent.width != u32::MAX { limits.current_extent }
            else { vk::Extent2D { width: size.0.clamp(low.width, high.width), height: size.1.clamp(low.height, high.height) } };
        let modes = s.surfaces.get_physical_device_surface_present_modes(self.physical, s.surface).map_err(text)?;
        let free = [vk::PresentModeKHR::MAILBOX, vk::PresentModeKHR::IMMEDIATE].into_iter().find(|m| modes.contains(m));
        let mode = if vsync { vk::PresentModeKHR::FIFO } else { free.unwrap_or(vk::PresentModeKHR::FIFO) };
        let mut count = limits.min_image_count + (mode == vk::PresentModeKHR::MAILBOX) as u32;
        if limits.max_image_count > 0 { count = count.min(limits.max_image_count) }
        let alpha = [vk::CompositeAlphaFlagsKHR::OPAQUE, vk::CompositeAlphaFlagsKHR::INHERIT].into_iter()
            .find(|a| limits.supported_composite_alpha.contains(*a)).unwrap_or(vk::CompositeAlphaFlagsKHR::PRE_MULTIPLIED);
        let old = s.swapchain;
        let new = s.swaps.create_swapchain(&vk::SwapchainCreateInfoKHR::default().surface(s.surface).min_image_count(count).image_format(self.format)
            .image_color_space(vk::ColorSpaceKHR::SRGB_NONLINEAR).image_extent(extent).image_array_layers(1).image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT)
            .pre_transform(limits.current_transform).composite_alpha(alpha).present_mode(mode).clipped(true).old_swapchain(old), None).map_err(text)?;
        for (_, view, shown) in s.images.drain(..) { d.destroy_image_view(view, None); d.destroy_semaphore(shown, None) }
        s.swaps.destroy_swapchain(old, None);
        s.swapchain = new;
        for image in s.swaps.get_swapchain_images(new).map_err(text)? {
            s.images.push((image, view(d, image, self.format)?, d.create_semaphore(&Default::default(), None).map_err(text)?));
        }
        (s.size, s.vsync) = (size, vsync);
        Ok(())
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: once the card is idle nothing uses these objects, each destroyed once and before its owner
        unsafe {
            let d = &self.device;
            let _ = d.device_wait_idle();
            if let Some(s) = &mut self.screen {
                for (_, view, shown) in s.images.drain(..) { d.destroy_image_view(view, None); d.destroy_semaphore(shown, None) }
                s.swaps.destroy_swapchain(s.swapchain, None);
                s.surfaces.destroy_surface(s.surface, None);
            }
            for b in [&self.picture, &self.colors, &self.trail] { b.destroy(d) }
            for f in &self.flights { f.data.destroy(d); d.destroy_fence(f.done, None); d.destroy_semaphore(f.ready, None); d.destroy_query_pool(f.times, None) }
            for p in [self.draw, self.between, self.search, self.show, self.stage] { d.destroy_pipeline(p, None) }
            d.destroy_pipeline_layout(self.layout, None);
            d.destroy_descriptor_pool(self.sets, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
            d.destroy_command_pool(self.pool, None);
            d.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

impl Buffer {
    /// SAFETY: the card must no longer use it.
    unsafe fn destroy(&self, d: &Device) { d.destroy_buffer(self.buffer, None); d.free_memory(self.memory, None) }
}

/// Memory of the first kind that exists among `wanted`.
unsafe fn allocate(d: &Device, types: &vk::PhysicalDeviceMemoryProperties, need: vk::MemoryRequirements, wanted: &[vk::MemoryPropertyFlags]) -> Res<vk::DeviceMemory> {
    for flags in wanted {
        for i in 0..types.memory_type_count {
            if need.memory_type_bits >> i & 1 == 0 || !types.memory_types[i as usize].property_flags.contains(*flags) { continue }
            if let Ok(m) = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(need.size).memory_type_index(i), None) { return Ok(m) }
        }
    }
    Err("Vulkan: not enough memory on the graphics card".into())
}

unsafe fn buffer(d: &Device, types: &vk::PhysicalDeviceMemoryProperties, len: usize, wanted: &[vk::MemoryPropertyFlags]) -> Res<Buffer> {
    let usage = vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST;
    let buffer = d.create_buffer(&vk::BufferCreateInfo::default().size(len as u64 * 4).usage(usage), None).map_err(text)?;
    let memory = allocate(d, types, d.get_buffer_memory_requirements(buffer), wanted)?;
    d.bind_buffer_memory(buffer, memory, 0).map_err(text)?;
    let words = if wanted[0].contains(vk::MemoryPropertyFlags::HOST_VISIBLE) {
        d.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).map_err(text)? as *mut u32
    } else { std::ptr::null_mut() };
    Ok(Buffer { buffer, memory, words, len })
}

unsafe fn view(d: &Device, image: vk::Image, format: vk::Format) -> Res<vk::ImageView> {
    d.create_image_view(&vk::ImageViewCreateInfo::default().image(image).view_type(vk::ImageViewType::TYPE_2D).format(format)
        .subresource_range(vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 }), None).map_err(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{colors, kept, trail};
    /// Skipped on a computer without a card.
    #[test]
    fn the_card_fades_old_pictures_like_the_processor() {
        let Ok(mut gpu) = Gpu::new(None) else { return };
        let (table, mut old) = (colors(false), Vec::new());
        gpu.set_colors(&table).unwrap();
        for (i, c) in [0x7FFFu16, 0, 0x1234, 0x7C1F, 0x7C1F].into_iter().enumerate() {
            let look = Look { filter: 0, colors: Vec::new(), zoom: 1.0, trail: Some(kept(1.0 / 144.0)), clouds: false, relief: true };
            let (_, shot) = gpu.read(Source::Pixels(&vec![c; 240 * H]), 240, &look, None, (240, H as u32)).unwrap();
            let mut fb = vec![table[c as usize]; 240 * H];
            trail(&mut fb, 240, &mut old, kept(1.0 / 144.0));
            for k in 0..3 {
                let (a, b) = (shot[(80 * 240 + 100) * 4 + k] as i32, (fb[80 * 240 + 100] >> (16 - 8 * k) & 255) as i32);
                assert!((a - b).abs() <= 1, "picture {i}: {a} on the card, {b} on the processor");
            }
        }
    }
}
