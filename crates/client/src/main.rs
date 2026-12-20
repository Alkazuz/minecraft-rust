//! Window, input and the frame loop.

mod args;
mod headless;
mod perf;

use std::collections::HashSet;
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Instant;

use mc_client::hud::{self, DebugStats, HudTheme};
use mc_client::container::SLOT_OUTSIDE;
use mc_client::{ConnectionState, Game, SoundEngine, Timer};
use mc_proto::net;
use mc_render::assets::Assets;
use mc_render::atlas;
use mc_render::camera::Camera;
use mc_render::{Renderer, Textures};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{CursorGrabMode, Window, WindowId};

fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let args = args::Args::parse()?;
    log::info!("{}", args.summary());

    if args.headless > 0.0 {
        let Some((host, port)) = args.server.clone() else {
            anyhow::bail!("--headless needs --server");
        };
        return headless::run(
            &args.assets_dir,
            &args.resource_packs,
            (host, port),
            args.username.clone(),
            args.view_distance,
            std::time::Duration::from_secs_f32(args.headless),
            args.auto_walk,
        );
    }

    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App { args, state: None };
    event_loop.run_app(&mut app)?;
    Ok(())
}

struct App {
    args: args::Args,
    state: Option<State>,
}

struct State {
    window: Arc<Window>,
    renderer: Renderer,
    game: Game,
    camera: Camera,
    timer: Timer,
    theme: HudTheme,
    show_debug: bool,
    keys: HashSet<KeyCode>,
    grabbed: bool,
    sensitivity: f32,

    fps_counter: perf::FpsCounter,
    frame_started: Instant,
    reported_meshes: bool,

    /// `Some` while the chat line is open for typing.
    chat_input: Option<String>,
    /// Cursor position in window pixels, for the container interface.
    mouse: (f32, f32),
    /// Set once `--screenshot` has been written.
    captured: bool,
    /// Time since the window title and the memory counter were refreshed.
    title_ms: f32,
    /// Whether a container was on screen last frame, to swap the cursor mode
    /// when the server opens one on its own (chests, furnaces...).
    window_was_open: bool,
    cached_rss_mb: f32,
    frame_count: u64,
    screenshot: Option<std::path::PathBuf>,
    screenshot_delay: f32,
    /// Optional fixed view direction, for comparable screenshots.
    look: Option<(f32, f32)>,
    /// Debug: a mob drawn in front of the camera to check the models.
    preview_mob: Option<u8>,
    sound: SoundEngine,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }

        let window = Arc::new(
            event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title("RustCraft 1.8.8")
                        .with_inner_size(LogicalSize::new(1280.0, 720.0)),
                )
                .expect("create window"),
        );

        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window.clone()).expect("create surface");

        let assets = Assets::new(&self.args.assets_dir, &self.args.resource_packs);
        let atlas = Arc::new(atlas::build(&assets, &[]));
        let entity_atlas = atlas::build_entity_atlas(&assets);
        let gui_atlas = atlas::build_gui_atlas(&assets);
        let item_atlas = atlas::build_item_atlas(&assets);
        log::info!(
            "gui atlas {}x{} ({} sheets), item atlas {}x{} ({} sprites)",
            gui_atlas.width,
            gui_atlas.height,
            gui_atlas.rects.len(),
            item_atlas.width,
            item_atlas.height,
            item_atlas.rects.len()
        );
        log::info!(
            "atlas {}x{} ({} px cells, {} animated), entity atlas {}x{}",
            atlas.width,
            atlas.height,
            atlas.cell,
            atlas.animated.len(),
            entity_atlas.width,
            entity_atlas.height
        );

        let sound = SoundEngine::new(std::sync::Arc::new(Assets::new(
            &self.args.assets_dir,
            &self.args.resource_packs,
        )));
        let textures = Textures {
            font: assets.font(),
            clouds: assets.texture("environment/clouds"),
            sun: assets.texture("environment/sun"),
            moon: assets.texture("environment/moon_phases"),
        };
        let renderer = Renderer::new(
            &instance,
            surface,
            window.inner_size().width,
            window.inner_size().height,
            &atlas,
            &entity_atlas,
            &gui_atlas,
            &item_atlas,
            textures,
        );

        let colorizer = Arc::new(mc_render::Colorizer::new(&assets));
        let mut game = Game::new(
            atlas,
            &entity_atlas.rects,
            Arc::new(gui_atlas),
            Arc::new(item_atlas),
            self.args.view_distance,
            self.args.mesh_threads,
            colorizer,
        );

        if let Some(t) = self.args.time {
            game.world_time = t;
            game.time_override = Some(t);
            game.daylight_cycle = false;
        }

        if self.args.demo_items {
            game.fill_demo_inventory();
            game.spawn_demo_items();
        }
        if self.args.open_inventory {
            game.open_player_inventory();
        }

        if let Some((host, port)) = &self.args.server {
            let (tx, rx) = channel();
            let net = net::spawn(host.clone(), *port, self.args.username.clone(), false, tx);
            game.connect(host.clone(), *port, self.args.username.clone(), rx, net);
        }

        let mut camera = Camera::new();
        camera.fov = self.args.fov;
        camera.aspect = window.inner_size().width as f32 / window.inner_size().height.max(1) as f32;
        camera.far = (self.args.view_distance as f32 * 16.0 * 2.0).max(256.0);
        camera.fog_end = ((self.args.view_distance as f32 * 16.0 - 16.0).max(64.0)) as f64;
        camera.fog_start = camera.fog_end * 0.55;
        camera.update();

        let mut state = State {
            window,
            renderer,
            game,
            camera,
            timer: Timer::new(20.0),
            theme: HudTheme::default(),
            show_debug: true,
            keys: HashSet::new(),
            grabbed: false,
            // Vanilla's default slider position (50%).
            sensitivity: 0.5,
            fps_counter: perf::FpsCounter::default(),
            frame_started: Instant::now(),
            reported_meshes: false,
            chat_input: None,
            mouse: (0.0, 0.0),
            captured: false,
            title_ms: 0.0,
            window_was_open: false,
            cached_rss_mb: 0.0,
            frame_count: 0,
            screenshot: self.args.screenshot.clone(),
            screenshot_delay: self.args.screenshot_delay,
            look: self.args.look,
            preview_mob: self.args.preview_mob,
            sound,
        };
        // The cursor stays free until the player clicks in the window: grabbing
        // at startup locks it inside the game and the other windows stop
        // answering until the user alt-tabs away.
        state.window.focus_window();
        self.state = Some(state);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(state) = self.state.as_mut() else { return };

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    state.renderer.resize(size.width, size.height);
                    state.camera.aspect = size.width as f32 / size.height as f32;
                    state.camera.update();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let physical = event.physical_key;
                if event.state == ElementState::Pressed {
                    if let PhysicalKey::Code(code) = physical {
                        state.keys.insert(code);
                    }
                    state.on_key_pressed(physical, event.text.as_deref());
                } else if let PhysicalKey::Code(code) = physical {
                    state.keys.remove(&code);
                }
                state.apply_input();
            }
            WindowEvent::CursorMoved { position, .. } => {
                state.mouse = (position.x as f32, position.y as f32);
            }
            WindowEvent::MouseInput { state: button_state, button, .. } => {
                let pressed = button_state == ElementState::Pressed;
                if state.game.window_open() {
                    if !pressed {
                        return;
                    }
                    let button_id: i8 = match button {
                        MouseButton::Left => 0,
                        MouseButton::Right => 1,
                        MouseButton::Middle => 2,
                        _ => return,
                    };
                    state.click_in_window(button_id);
                    return;
                }
                match button {
                    MouseButton::Left => state.game.attack = pressed,
                    MouseButton::Right => state.game.use_item = pressed,
                    _ => {}
                }
                // Clicking with a free cursor captures it, like vanilla.
                if pressed && !state.grabbed {
                    state.grab_mouse(true);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if state.grabbed {
                    let steps = match delta {
                        winit::event::MouseScrollDelta::LineDelta(_, y) => y.round() as i8,
                        winit::event::MouseScrollDelta::PixelDelta(pos) => {
                            (pos.y / 40.0).round() as i8
                        }
                    };
                    if steps != 0 {
                        let next = (state.game.held_slot - steps).rem_euclid(9);
                        state.game.select_slot(next);
                    }
                }
            }
            WindowEvent::Focused(focused) => {
                if !focused {
                    state.grab_mouse(false);
                    state.game.attack = false;
                    state.game.use_item = false;
                } else if state.chat_input.is_none() && !state.game.window_open() {
                    // The grab is refused while the window has no focus, so it
                    // has to be taken again when focus comes back.
                    state.grab_mouse(true);
                }
            }
            WindowEvent::RedrawRequested => {
                state.frame(Instant::now());
            }
            _ => {}
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: winit::event::DeviceId,
        event: DeviceEvent,
    ) {
        let Some(state) = self.state.as_mut() else { return };
        if let DeviceEvent::MouseMotion { delta } = event {
            if state.grabbed && state.chat_input.is_none() && !state.game.window_open() {
                // `EntityRenderer.updateCameraAndRender`: the raw delta is
                // scaled by the sensitivity slider and handed to
                // `EntityLivingBase.setAngles`.
                let f = state.sensitivity * 0.6 + 0.2;
                let scale = f * f * f * 8.0;
                // winit reports screen deltas (down positive); vanilla feeds
                // LWJGL's y-up delta into `setAngles`, which subtracts it.
                state.game
                    .player
                    .turn(delta.0 as f32 * scale, -delta.1 as f32 * scale);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(state) = self.state.as_ref() else { return };
        state.window.request_redraw();
        if state.captured {
            event_loop.exit();
        }
    }
}

impl State {
    fn grab_mouse(&mut self, grab: bool) {
        if grab {
            // A grab on an unfocused window is refused, and `Confined` would
            // then trap the cursor inside the game so no other window could be
            // clicked; only confine the cursor while we do own the focus.
            let ok = self.window.set_cursor_grab(CursorGrabMode::Locked).is_ok()
                || (self.window.has_focus()
                    && self.window.set_cursor_grab(CursorGrabMode::Confined).is_ok());
            self.grabbed = ok;
            self.window.set_cursor_visible(!ok);
            if !ok {
                log::warn!("cursor grab refused; click the window to capture the mouse");
            }
        } else {
            let _ = self.window.set_cursor_grab(CursorGrabMode::None);
            self.grabbed = false;
            self.window.set_cursor_visible(true);
        }
    }

    fn on_key_pressed(&mut self, physical: PhysicalKey, text: Option<&str>) {
        // While the chat line is open, keys belong to the text field.
        if self.chat_input.is_some() {
            let PhysicalKey::Code(code) = physical else { return };
            match code {
                KeyCode::Escape => self.chat_input = None,
                KeyCode::Enter | KeyCode::NumpadEnter => {
                    if let Some(line) = self.chat_input.take() {
                        if !line.is_empty() {
                            self.game.send_chat(&line);
                        }
                    }
                    self.grab_mouse(true);
                }
                KeyCode::Backspace => {
                    if let Some(line) = self.chat_input.as_mut() {
                        line.pop();
                    }
                }
                _ => {
                    if let (Some(line), Some(text)) = (self.chat_input.as_mut(), text) {
                        if !text.chars().any(|c| c.is_control()) {
                            line.push_str(text);
                        }
                    }
                }
            }
            return;
        }

        let PhysicalKey::Code(code) = physical else { return };

        // While a container is open the keyboard drives that window.
        if self.game.window_open() {
            match code {
                KeyCode::KeyE | KeyCode::Escape => {
                    self.game.close_window();
                    self.grab_mouse(true);
                }
                KeyCode::Digit1 => self.swap_hovered(0),
                KeyCode::Digit2 => self.swap_hovered(1),
                KeyCode::Digit3 => self.swap_hovered(2),
                KeyCode::Digit4 => self.swap_hovered(3),
                KeyCode::Digit5 => self.swap_hovered(4),
                KeyCode::Digit6 => self.swap_hovered(5),
                KeyCode::Digit7 => self.swap_hovered(6),
                KeyCode::Digit8 => self.swap_hovered(7),
                KeyCode::Digit9 => self.swap_hovered(8),
                KeyCode::KeyQ => {
                    let all = self.keys.contains(&KeyCode::ControlLeft);
                    self.game.drop_from_window(all);
                }
                KeyCode::F3 => self.show_debug = !self.show_debug,
                _ => {}
            }
            return;
        }

        match code {
            KeyCode::Escape => {
                if self.grabbed {
                    self.grab_mouse(false);
                }
            }
            KeyCode::KeyE => {
                self.game.open_player_inventory();
                self.grab_mouse(false);
            }
            KeyCode::F3 => self.show_debug = !self.show_debug,
            KeyCode::F11 => {
                let fullscreen = self.window.fullscreen().is_none();
                self.window.set_fullscreen(if fullscreen {
                    Some(winit::window::Fullscreen::Borderless(None))
                } else {
                    None
                });
            }
            KeyCode::F1 => {
                self.theme.text_scale = if self.theme.text_scale > 1.0 { 1.0 } else { 2.0 }
            }
            KeyCode::KeyT | KeyCode::Slash => {
                self.chat_input =
                    Some(if code == KeyCode::Slash { "/".into() } else { String::new() });
                let _ = self.window.set_cursor_grab(CursorGrabMode::None);
                self.window.set_cursor_visible(true);
            }
            KeyCode::Digit1 => self.game.select_slot(0),
            KeyCode::Digit2 => self.game.select_slot(1),
            KeyCode::Digit3 => self.game.select_slot(2),
            KeyCode::Digit4 => self.game.select_slot(3),
            KeyCode::Digit5 => self.game.select_slot(4),
            KeyCode::Digit6 => self.game.select_slot(5),
            KeyCode::Digit7 => self.game.select_slot(6),
            KeyCode::Digit8 => self.game.select_slot(7),
            KeyCode::Digit9 => self.game.select_slot(8),
            KeyCode::KeyF => {
                if self.game.player.motion.allow_flying {
                    self.game.player.motion.flying = !self.game.player.motion.flying;
                }
            }
            _ => {
                if !self.grabbed {
                    self.grab_mouse(true);
                }
            }
        }
    }

    /// Routes a click to the open window using the cursor position.
    fn click_in_window(&mut self, button: i8) {
        let (width, height) = (self.renderer.config.width, self.renderer.config.height);
        let slot = hud::slot_under_mouse(&self.game, width, height, self.mouse)
            .map(|index| index as i16)
            .unwrap_or(SLOT_OUTSIDE);
        let shift = self.keys.contains(&KeyCode::ShiftLeft);
        let mode = if shift && slot != SLOT_OUTSIDE { 1 } else { 0 };
        self.game.click_slot(slot, button, mode);
    }

    /// Number keys inside a window swap the hovered stack with the hotbar.
    fn swap_hovered(&mut self, hotbar: i8) {
        let (width, height) = (self.renderer.config.width, self.renderer.config.height);
        if let Some(slot) = hud::slot_under_mouse(&self.game, width, height, self.mouse) {
            self.game.swap_with_hotbar(slot as i16, hotbar);
        }
    }

    fn apply_input(&mut self) {
        if self.chat_input.is_some() || self.game.window_open() {
            let input = &mut self.game.player.input;
            input.forward = false;
            input.back = false;
            input.left = false;
            input.right = false;
            input.jump = false;
            input.sneak = false;
            input.sprint = false;
            return;
        }

        let keys = &self.keys;
        let has = |code: KeyCode| keys.contains(&code);
        let input = &mut self.game.player.input;
        input.forward = has(KeyCode::KeyW);
        input.back = has(KeyCode::KeyS);
        input.left = has(KeyCode::KeyA);
        input.right = has(KeyCode::KeyD);
        input.jump = has(KeyCode::Space);
        input.sneak = has(KeyCode::ShiftLeft);
        input.sprint = has(KeyCode::ControlLeft);
    }

    fn frame(&mut self, now: Instant) {
        let frame_ms = (now - self.frame_started).as_secs_f32() * 1000.0;
        self.frame_started = now;
        self.fps_counter.frame(frame_ms);

        let t_start = Instant::now();

        self.timer.update();
        let ticks = self.timer.elapsed_ticks.min(10);
        for _ in 0..ticks {
            self.game.tick();
        }
        let t_tick = Instant::now();

        self.game.poll_network();

        // A window opened by the server frees the cursor, and closing it grabs
        // the cursor again unless the chat line is in use.
        let open = self.game.window_open();
        if open != self.window_was_open {
            self.window_was_open = open;
            if open {
                self.grab_mouse(false);
                self.game.attack = false;
                self.game.use_item = false;
            } else if self.chat_input.is_none() {
                self.grab_mouse(true);
            }
        }
        let t_net = Instant::now();
        self.game.update_meshes(&mut self.renderer);
        let t_mesh = Instant::now();

        // Sound events queued by this tick's interaction and movement.
        for (path, volume) in std::mem::take(&mut self.game.sounds) {
            self.sound.play(&path, volume);
        }

        if !self.reported_meshes && self.renderer.mesh_count() > 0 {
            self.reported_meshes = true;
            log::info!(
                "world online: {} sections on the GPU, {} chunks loaded",
                self.renderer.mesh_count(),
                self.game.world.chunk_count()
            );
        }

        self.renderer.update_animations(self.fps_counter.elapsed_ms());

        // Camera follows the player's eye, interpolated between ticks like
        // vanilla: without the partial-tick blend the whole world moves in 20
        // discrete steps per second and looks like 20 fps.
        let partial = self.timer.render_partial_ticks;
        let player = &self.game.player;
        let eye = player.eye_height();
        let pos = player.motion.pos;
        let prev = player.prev_pos;
        let blend = partial as f64;
        self.camera.pos = [
            prev[0] + (pos[0] - prev[0]) * blend,
            prev[1] + (pos[1] - prev[1]) * blend + eye,
            prev[2] + (pos[2] - prev[2]) * blend,
        ];
        self.camera.yaw = player.prev_yaw + (player.motion.yaw - player.prev_yaw) * partial;
        self.camera.pitch =
            player.prev_pitch + (player.motion.pitch - player.prev_pitch) * partial;
        if let Some((yaw, pitch)) = self.look {
            self.camera.yaw = yaw;
            self.camera.pitch = pitch;
        }
        self.camera.update();

        // Entity and selection geometry for this frame.
        // Debug: a mob parked in front of the camera, to check the models.
        if let Some(mob) = self.preview_mob {
            let yaw = self.camera.yaw.to_radians();
            let (fx, fz) = (-yaw.sin() as f64, yaw.cos() as f64);
            let ground = self.camera.pos[1] - eye;
            let pos = [self.camera.pos[0] + fx * 3.0, ground, self.camera.pos[2] + fz * 3.0];
            let mut model = mc_client::RemoteEntity::new(
                -999,
                mc_client::EntityKind::Mob { mob_type: mob, name: String::new() },
                pos,
            );
            model.yaw = self.camera.yaw + 180.0;
            model.target_yaw = model.yaw;
            model.prev_yaw = model.yaw;
            self.game.entities.clear();
            self.game.entities.insert(model);
        }
        let camera_pos = self.camera.pos;
        let mut entities = self.game.build_entity_geometry(camera_pos, partial);
        let (mut held_block, mut held_item, mut held_arm) =
            self.game.build_held_item(camera_pos);
        self.game.build_item_entities(
            camera_pos,
            &mut held_block,
            &mut held_item,
            self.game.tick_count,
        );
        entities.append(&mut held_arm);
        self.renderer.set_entity_vertices(entities);
        self.renderer.set_held_vertices(held_block, held_item);
        self.renderer.set_outline_vertices(self.game.build_outline());

        let (width, height) = (self.renderer.config.width, self.renderer.config.height);
        self.renderer.begin_hud();
        if self.game.window_open() {
            hud::draw_container(
                &mut self.renderer,
                &self.game,
                width,
                height,
                Some(self.mouse),
                &self.theme,
            );
        } else {
            hud::draw_crosshair(&mut self.renderer, width, height);
            hud::draw_player_stats(&mut self.renderer, &self.game, width, height);
            hud::draw_hotbar(&mut self.renderer, &self.game, width, height);
        }

        if self.show_debug {
            let stats = DebugStats {
                fps: self.fps_counter.fps(),
                frame_ms: self.fps_counter.average_ms(),
                x: player.motion.pos[0],
                y: player.motion.pos[1],
                z: player.motion.pos[2],
                yaw: player.motion.yaw,
                pitch: player.motion.pitch,
                chunks: self.game.world.chunk_count(),
                sections_drawn: self.renderer.visible_sections(&self.camera),
                sections_queued: self.game.meshes.in_flight(),
                gpu_bytes: self.renderer.gpu_bytes,
                chunk_bytes: self.game.world.chunk_bytes(),
                rss_mb: self.cached_rss_mb,
                packet_count: self.game.entities.len() as u64,
                tick: self.game.tick_count,
                view_distance: self.game.view_distance,
                sprinting: player.motion.sprinting,
                flying: player.motion.flying,
                on_ground: player.motion.on_ground,
                server: self.game.server_address.clone(),
                username: self.game.username.clone(),
                world_time: self.game.world_time,
                sun: self.game.sun_brightness(),
                gamma: self.game.gamma,
                daylight_cycle: self.game.daylight_cycle,
            };
            hud::draw_debug(&mut self.renderer, &stats, &self.theme);
        }

        hud::draw_chat(&mut self.renderer, &self.game.chat, height, &self.theme);

        if let Some(input) = &self.chat_input {
            hud::draw_chat_input(&mut self.renderer, input, width, height, &self.theme);
        }

        if let Some(reason) = &self.game.disconnect_reason {
            if self.game.state == ConnectionState::Disconnected {
                let text = format!("Disconnected: {reason}");
                let text_w = self.renderer.text_width(&text, 2.0);
                hud::draw_text_shadowed(
                    &mut self.renderer,
                    &text,
                    width as f32 * 0.5 - text_w * 0.5,
                    40.0,
                    2.0,
                    [255, 96, 96, 255],
                );
            }
        }

        let t_geom = Instant::now();

        let sky = self.game.sky();
        self.renderer.set_cloud_vertices(&self.game.build_clouds());
        let (sun, moon) = self.game.build_celestial(&self.camera);
        self.renderer.set_celestial(&sun, &moon);

        if let Some(path) = self.screenshot.clone() {
            if !self.captured && self.fps_counter.elapsed_ms() >= self.screenshot_delay * 1000.0 {
                self.captured = true;
                match self.renderer.capture(&path, &self.camera, sky) {
                    Ok(()) => log::info!(
                        "screenshot: {} ({} chunks, {} sections on the GPU, {} fps)",
                        path.display(),
                        self.game.world.chunk_count(),
                        self.renderer.mesh_count(),
                        self.fps_counter.fps()
                    ),
                    Err(e) => log::error!("screenshot failed: {e}"),
                }
            }
        }

        let t_hud = Instant::now();
        self.renderer.render(&self.camera, sky);
        let t_draw = Instant::now();

        if log::log_enabled!(log::Level::Debug) && (self.frame_count < 40 || self.frame_count % 30 == 0) {
            let ms = |a: Instant, b: Instant| b.saturating_duration_since(a).as_secs_f32() * 1000.0;
            log::debug!(
                "frame {frame_ms:.1} ms | tick {:.2} | net {:.2} | mesh {:.2} | geom {:.2} | hud {:.2} | draw {:.2}",
                ms(t_start, t_tick),
                ms(t_tick, t_net),
                ms(t_net, t_mesh),
                ms(t_mesh, t_geom),
                ms(t_geom, t_hud),
                ms(t_hud, t_draw)
            );
        }
        self.frame_count += 1;
        if log::log_enabled!(log::Level::Debug) {
            log::debug!("  frame start gap {:.1} ms", frame_ms);
        }

        // Win32 title changes and process-memory queries are syscalls: doing
        // them every frame costs more than drawing the world at 1000 fps.
        self.title_ms += frame_ms;
        if self.title_ms >= 250.0 {
            self.title_ms = 0.0;
            self.cached_rss_mb = perf::resident_mb();
            self.window.set_title(&format!(
                "RustCraft 1.8.8 — {} fps — {} chunks — {} entities",
                self.fps_counter.fps(),
                self.game.world.chunk_count(),
                self.game.entities.len()
            ));
        }
    }
}
