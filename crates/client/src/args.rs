//! Command line arguments.

use std::path::PathBuf;

pub struct Args {
    pub server: Option<(String, u16)>,
    pub username: String,
    pub assets_dir: PathBuf,
    pub resource_packs: Vec<PathBuf>,
    pub view_distance: i32,
    pub fov: f32,
    pub mesh_threads: usize,
    /// Run without a window for this many seconds (0 = interactive).
    pub headless: f32,
    pub auto_walk: bool,
    /// Write one rendered frame to this PNG and exit (0 = interactive).
    pub screenshot: Option<PathBuf>,
    /// Seconds to let the world load before the screenshot is taken.
    pub screenshot_delay: f32,
    /// Opens the player inventory at start (used to check the GUI).
    pub open_inventory: bool,
    /// Fills the inventory with sample stacks, to check the item icons.
    pub demo_items: bool,
    /// Freezes the world time at this tick count, for A/B screenshots against
    /// the Java client at a known time of day.
    pub time: Option<i64>,
    /// Overrides the view direction for screenshots (yaw, pitch in degrees).
    pub look: Option<(f32, f32)>,
    /// Draws one synthetic mob of this id in front of the camera, to check the
    /// models without hunting for the mob in the world.
    pub preview_mob: Option<u8>,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            server: None,
            username: "Player".to_string(),
            assets_dir: default_assets_dir(),
            resource_packs: Vec::new(),
            view_distance: 8,
            fov: 70.0,
            mesh_threads: std::thread::available_parallelism()
                .map(|n| (n.get() / 2).max(1))
                .unwrap_or(2),
            headless: 0.0,
            auto_walk: false,
            screenshot: None,
            screenshot_delay: 8.0,
            open_inventory: false,
            demo_items: false,
            time: None,
            look: None,
            preview_mob: None,
        }
    }
}

impl Args {
    pub fn parse() -> anyhow::Result<Self> {
        let mut args = Args::default();
        let mut it = std::env::args().skip(1);

        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--server" | "-s" => {
                    let value = it.next().ok_or_else(|| anyhow::anyhow!("--server needs a value"))?;
                    args.server = Some(parse_address(&value));
                }
                "--username" | "-u" => {
                    args.username = it.next().ok_or_else(|| anyhow::anyhow!("--username needs a value"))?;
                }
                "--assets" | "-a" => {
                    args.assets_dir = PathBuf::from(
                        it.next().ok_or_else(|| anyhow::anyhow!("--assets needs a path"))?,
                    );
                }
                "--resource-pack" | "-p" => {
                    let path = it
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--resource-pack needs a path"))?;
                    args.resource_packs.push(PathBuf::from(path));
                }
                "--view-distance" | "-v" => {
                    let value = it.next().ok_or_else(|| anyhow::anyhow!("--view-distance needs a value"))?;
                    args.view_distance = value.parse().unwrap_or(8).clamp(2, 32);
                }
                "--fov" => {
                    let value = it.next().ok_or_else(|| anyhow::anyhow!("--fov needs a value"))?;
                    args.fov = value.parse::<f32>().unwrap_or(70.0).clamp(30.0, 110.0);
                }
                "--mesh-threads" => {
                    let value = it.next().ok_or_else(|| anyhow::anyhow!("--mesh-threads needs a value"))?;
                    args.mesh_threads = value.parse().unwrap_or(2).max(1);
                }
                "--headless" => {
                    let value = it.next().ok_or_else(|| anyhow::anyhow!("--headless needs seconds"))?;
                    args.headless = value.parse().unwrap_or(10.0);
                }
                "--auto-walk" => args.auto_walk = true,
                "--open-inventory" => args.open_inventory = true,
                "--demo-items" => args.demo_items = true,
                "--yaw" => {
                    let yaw = it.next().ok_or_else(|| anyhow::anyhow!("--yaw needs a value"))?;
                    let pitch = it.next().unwrap_or_else(|| "0".to_string());
                    args.look = Some((
                        yaw.parse::<f32>().unwrap_or(0.0),
                        pitch.parse::<f32>().unwrap_or(0.0),
                    ));
                }
                "--mob" => {
                    let value = it.next().ok_or_else(|| anyhow::anyhow!("--mob needs an id"))?;
                    args.preview_mob = value.parse::<u8>().ok();
                }
                "--time" => {
                    let value = it.next().ok_or_else(|| anyhow::anyhow!("--time needs a value"))?;
                    args.time = value.parse::<i64>().ok();
                }
                "--screenshot" => {
                    let path = it
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--screenshot needs a path"))?;
                    args.screenshot = Some(PathBuf::from(path));
                }
                "--screenshot-delay" => {
                    let value = it
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--screenshot-delay needs seconds"))?;
                    args.screenshot_delay = value.parse::<f32>().unwrap_or(8.0).clamp(0.0, 120.0);
                }
                "--help" | "-h" => {
                    println!("{}", HELP);
                    std::process::exit(0);
                }
                other => {
                    // A bare argument is treated as a server address.
                    if !other.starts_with('-') {
                        args.server = Some(parse_address(other));
                    } else {
                        anyhow::bail!("unknown argument: {other}");
                    }
                }
            }
        }

        Ok(args)
    }

    pub fn summary(&self) -> String {
        format!(
            "server={:?} user={} assets={} view={} threads={}",
            self.server,
            self.username,
            self.assets_dir.display(),
            self.view_distance,
            self.mesh_threads
        )
    }
}

fn parse_address(value: &str) -> (String, u16) {
    match value.rsplit_once(':') {
        Some((host, port)) => (host.to_string(), port.parse().unwrap_or(25565)),
        None => (value.to_string(), 25565),
    }
}

/// Where the game should look for `objects/` + `indexes/`.
///
/// Defaults to the standard launcher directory so a normal installation works
/// without any arguments. Nothing is copied: assets are read in place.
fn default_assets_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("MC_ASSETS") {
        return PathBuf::from(dir);
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let path = PathBuf::from(appdata).join(".minecraft").join("assets");
        if path.join("indexes").is_dir() {
            return path;
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let path = PathBuf::from(home).join(".minecraft").join("assets");
        if path.join("indexes").is_dir() {
            return path;
        }
    }
    PathBuf::from("assets")
}

const HELP: &str = "\
RustCraft — a Minecraft 1.8.8 client written in Rust

USAGE:
    rustcraft [SERVER] [OPTIONS]

OPTIONS:
    -s, --server <host[:port]>      Server to join (default port 25565)
    -u, --username <name>           Username sent to the server
    -a, --assets <dir>              Minecraft assets directory (objects/ + indexes/)
    -p, --resource-pack <path>      Java resource pack (.zip or folder); repeatable
    -v, --view-distance <n>         Render distance in chunks (2-32)
        --fov <degrees>             Field of view
        --mesh-threads <n>          Chunk meshing worker threads
        --headless <seconds>        Run without a window (protocol/movement test)
        --auto-walk                 Hold the forward key (useful with --headless)
        --screenshot <path>         Render one frame to a PNG and exit
        --screenshot-delay <secs>   Wait this long before the screenshot (default 8)
        --mob <id>                  Draw this mob in front of the camera (debug)
        --open-inventory            Show the player inventory on start

KEYS:
    WASD move · Space jump · Shift sneak/sprint · F3 debug · F1 text size
    F11 fullscreen · Esc release mouse · click to grab
";
