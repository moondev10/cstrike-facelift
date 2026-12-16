# cstrike-facelift: Counter-Strike 1.6 with CS2 graphics

**Counter-Strike 1.6 with Counter-Strike 2's looks.** Play on any CS 1.6 server, with the same
movement, recoil and hitboxes, while you see CS2's weapons with the skins, knives and gloves you
pick, CS2's agents, HUD, menus, lighting, effects and sounds, and the maps' textures redrawn
sharper by AI.

**[Download the latest release](https://github.com/moondev10/cstrike-facelift/releases/latest)**
(Windows 10/11 x64; CS 1.6 and CS2 installed through Steam).

![Inspecting a Butterfly Knife | Doppler on de_dust2's mid](docs/media/butterfly_doppler.jpg)

![1.6, 1.6 with AI textures, CS2 lighting, CS2 lighting with AI textures](docs/media/compare_grid.jpg)

![Original textures against the AI-upscaled ones](docs/media/upscale.jpg)

Built on [cstrike_rust](https://github.com/moondev10/cstrike_rust), the Counter-Strike 1.6 client
in Rust. The game, its protocol and its gameplay stay those of 1.6; only what you see and hear
changes, and only on your screen.

## What is in it

- **The CS2 layer** (`addons/cs2`), on with the launcher's *CS2 look* switch (or `CS2_MODELS=1`):
  - CS2's weapon and knife models in first person, inspected with `+lookatweapon`, with CS2's view
    model motion; skins, stickers and gloves from a loadout menu (F6 or `cs2_menu`);
  - CS2's agents on the players, posed by the 1.6 animation, and CS2's weapons in the world;
  - the map lit as CS2 lights its maps, CS2's decals, post-processing, scope and flashbang; its
    colours CS2's own, more vivid, or like 1.6's;
  - CS2's effects: muzzle flashes, shell casings, grenades, smokes, weather;
  - CS2's HUD and crosshair, main menu with its scene, pause menu, sounds, and the look of the game
    UI's dialogs.
  
  Each part has its own switch in the main menu's settings, kept as cvars (`cs2_world`,
  `cs2_world_colours`, `cs2_player_models`, `cs2_world_weapons`, `cs2_legs`, `cs2_own_shadow`,
  `cs2_scope`, `cs2_sky`, `cs2_grenades`, `cs2_target_id`, `cs2_glow_teammates`,
  `cs2_viewmodel_motion`). For a weaker GPU the video tab's *Performance* section draws the world
  at a share of the resolution (`cs2_render_scale`, at once) and turns down the antialiasing
  (`cs2_msaa`) and the sun's shadows (`cs2_shadows`), those two from the next start.
- **The texture upscaler** (`addons/upscale`): the map's textures redrawn four times sharper by a
  neural network, and a relief map the CS2 world lights per texel. It runs ONNX Runtime with
  DirectML on the GPU; the launcher downloads the runtime and the models (pinned addresses and
  SHA-256). Upscaled textures are cached beside the game. `upscale 0` turns it off.
- **CS:GO's net graph** (`addons/netgraph`): the engine's `net_graph` drawn as CS:GO draws it, or
  in looks of its own (`net_graphstyle` 1 a line, 2 a panel, 3 bars; `net_graphpos` 0 to 5 the
  bottom's or the top's left, right or middle). On unless `CSGO_NETGRAPH=0`.
- **The launcher** (`addons/launcher`): the recent servers in a slide show over CS2's
  screenshots of their maps, Steam friends in Counter-Strike, the releases, Start Game, and the
  settings (where Half-Life and Counter-Strike 2 are, the switches, the upscaler's downloads).
  The first start in the CS2 look takes a few seconds more while the game prepares its shaders
  (kept in `cs2_shaders/` beside it). As it opens it asks GitHub for the releases and, when there
  is a newer one, shows a link to its page; nothing is downloaded or installed by itself.
- **The executable** (`addons/client`): the game (`cstrike-game` from cstrike_rust) with these
  plugins built in.

## Requirements

- Windows 10/11 x64 and a GPU with Direct3D 12 or Vulkan.
- Counter-Strike 1.6 installed through Steam (see cstrike_rust's README).
- For the CS2 look: Counter-Strike 2 installed through Steam (about 60 GB; the launcher finds it,
  or point it at the folder; `CS2_DIR` for the game run without the launcher).
- Rust 1.96 or newer.

## Build and run

```sh
cargo build --release
```

This gives `target/release/cstrike-launcher.exe` and `target/release/cstrike-game.exe`; keep them
in one folder (with `steam_api64.dll` for Steam authentication, as cstrike_rust describes). Start
the launcher, or the game directly:

```sh
CS2_MODELS=1 target/release/cstrike-game play
target/release/cstrike-game cs2-shot --map de_dust2 --cs2-map de_dust2 -o shot.png   # offline CS2 view
```

The core is a git dependency on a fixed cstrike_rust commit (`Cargo.toml`).

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
```

The lints and conventions are cstrike_rust's (`CONTRIBUTING.md` there). `unsafe` is allowed only in
the three FFI modules, each calling a library loaded at run time: the launcher's Steam friends list
(`steam_api64.dll`), CS2's video decoding (its FFmpeg) and CS2's binaural sound (its Steam Audio).
Code comments cite `docs/re/*.md` and `docs/deviations.md`: reverse-engineering notes and the list
of deliberate differences, not part of this repository.

## License

MIT, see [`LICENSE`](LICENSE).

This project is not affiliated with or endorsed by Valve. Counter-Strike, Counter-Strike 2 and
Steam are trademarks of Valve Corporation. It contains no game data and no Valve binaries; you need
your own copies of Counter-Strike 1.6 and, for the CS2 look, Counter-Strike 2.
