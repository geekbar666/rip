# rip

a minecraft launcher that looks like a terminal app... and the tui version actually is one

it launches vanilla, fabric, quilt, forge and neoforge. you can sign in with microsoft or just play offline, and add your own skins and capes with a 3d preview (it spins in the terminal too)

the skin you pick goes straight onto your minecraft account, and so does any cape mojang gave you. for your own capes rip puts the [minecraftcapes](https://modrinth.com/mod/minecraftcapes) mod in your fabric/quilt instances by itself, so you see them in game

## get it

there's two versions, grab whichever one you want from [releases](https://github.com/geekbar666/rip/releases/latest)

### just the window version

- windows: [rip-windows.exe](https://github.com/geekbar666/rip/releases/latest/download/rip-windows.exe)
- linux: [rip-linux](https://github.com/geekbar666/rip/releases/latest/download/rip-linux)

### just the tui (linux only)

[rip-tui-linux](https://github.com/geekbar666/rip/releases/latest/download/rip-tui-linux)

on linux make it runnable first

```
chmod +x rip-tui-linux
./rip-tui-linux
```

### or build it

```
cargo build --release --bin rip
cargo build --release --bin rip-tui
```
