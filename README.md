# rip

a minecraft launcher that looks like a terminal app... and the tui version actually is one

there's two in here:
- `rip` is the window version (linux + windows)
- `rip-tui` runs in your terminal, same menus and same keys

it launches vanilla, fabric, quilt, forge and neoforge. you can sign in with microsoft or just play offline, and add your own skins and capes with a 3d preview (it spins in the terminal too)

## get it

grab `rip-tui` from [releases](https://github.com/geekbar666/rip/releases) and run it

```
chmod +x rip-tui
./rip-tui
```

or build both yourself with rust

```
cargo build --release
```

you get `target/release/rip` and `target/release/rip-tui`

## keys

j k to move, l or enter to open, h or esc to go back, q to quit. press ? for the rest

on the play screen you can drag your player around with the mouse

## where stuff goes

instances, skins, capes and accounts are saved in `~/.local/share/rip` (`%APPDATA%\rip` on windows). set `RIP_DATA` if you want them somewhere else

the window version comes with jetbrains mono, its license is in `assets/fonts`
