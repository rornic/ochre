---
name: game-remote
description: Drive a running Ochre game over the Bevy Remote Protocol, to teleport the camera, set the time of day, read the game's state and take screenshots of what it renders. Use to see in the game a spot found with worldview, or to check a rendering change at a coordinate, instead of asking the user to fly there.
---

# Game remote

The sandbox starts `RemoteControlPlugin` only when `OCHRE_REMOTE` is set, so always launch it with `OCHRE_REMOTE=1` (`crates/ochre-gameplay/src/remote.rs`): a JSON-RPC server on `127.0.0.1`, port 15702 unless `OCHRE_REMOTE` is a port of 1024 or more (`OCHRE_REMOTE=1`, `on` and `true` all mean 15702; `0`, `off` and `false` mean off). It opens a game window, so ask the user before launching one on their desktop, and stop it when done.

## Start it

```
cargo build --release --example sandbox
(OCHRE_REMOTE=1 OCHRE_SEED=<seed> nohup cargo run --release --example sandbox > /tmp/game.log 2>&1 &)
until curl -s -o /dev/null -X POST http://127.0.0.1:15702; do sleep 3; done
```

Stop it by pid (`pgrep -f '^target/release/examples/sandbox'`), and check `/tmp/game.log` for a panic before trusting what it shows. Seeds aren't changed live: restart with another `OCHRE_SEED`.

## Call it

```
brp() { curl -s -X POST http://127.0.0.1:15702 -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"$1\",\"params\":${2:-null}}"; }
brp ochre.teleport '{"x":1200,"z":-340,"height":40,"yaw":90,"pitch":-20}'
brp ochre.time '{"day":0.3}'
brp ochre.screenshot                       # {"result":{"path":"target/remote/shot-<ms>.png"}}, taken on the next frame
brp ochre.screenshot '{"settle":true}'     # waits for the ground to load first
until brp ochre.state | grep -q '"last_shot":"target/remote/shot-<ms>.png"'; do sleep 1; done
```

Then read the PNG with the Read tool.

- `ochre.teleport {x, z, y?, height?, yaw?, pitch?}`: the eyes at `y`, else `height` blocks (default 3) over the highest ground or water round the spot. Yaw is a compass bearing in degrees (0 north, -z; 90 east, +x), pitch is degrees up. Leaving either out keeps the current view. Puts the player in fly mode.
- `ochre.time {day}`: 0 midnight, 0.25 sunrise, 0.5 noon. The weather follows the game's clock and position, and can't be set; launch with `OCHRE_CLEAR_SKY=1` for a sky without storms.
- `ochre.state`: seed, eye position (read the seed and where the user is from here, don't ask for F1 or the log), yaw, pitch, ground height and biome under the eye, time of day, weather, fps, `gpu_passes` (ms per render pass on the GPU, costliest first, when `DebugOverlayPlugin` is on), chunk and LOD node counts, `settled`, `shots_queued`, `last_shot`.
- `ochre.screenshot {path?, settle?}`: `path` is a bare .png file name, always saved in `target/remote` (anything with a directory is refused). Taken on the next frame, so a shot straight after a teleport may show ground still loading: poll `ochre.state`'s `settled`, or pass `settle: true` to wait for it (no chunk or LOD work for 30 frames and 2 s since the last teleport, or 90 s at most). Returns the path at once; `last_shot` shows it once written.

Bevy's own methods (`world.query`, `world.get_resources`, `rpc.discover`, ...) work too, for reflected components and resources.

## Pairing with worldview

Find the spot with the `worldview` skill (`/info` and `/export` on the same seed), then teleport there and screenshot. The two hold separate copies of the world; both read the map cache in `worlds/`.
