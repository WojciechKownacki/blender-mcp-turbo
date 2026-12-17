<div align="center">

# Blender MCP Turbo

**Say it. Watch Blender build it.**<br>
One plugin that lets **Claude Code** and **Codex** model, light, animate and render in the Blender on your screen.

<img src="docs/images/hero.webp" width="100%" alt="A typed sentence turns into a floating island with a cottage, a waterfall and lanterns, built step by step in Blender">

<sub>A real scene, built through this plugin: <a href="docs/examples/island.json">31 requests with 346 steps</a>, 0.74 s of work in Blender.<br>An AI model planned it beforehand over many tries; its thinking time is not counted. The film was rendered afterwards.</sub>

[**Install in a minute**](#install-in-a-minute) &nbsp;·&nbsp; [What you can ask for](#what-you-can-ask-for) &nbsp;·&nbsp; [Speed](#speed) &nbsp;·&nbsp; [Safety](#safety) &nbsp;·&nbsp; [Polski](README.pl.md)

</div>

## Install in a minute

You need [Blender 5.3 or newer](https://www.blender.org/download/) and one of the two assistants. No Python, no Rust, no keys to copy.

**Claude Code**

```
claude plugin marketplace add WojciechKownacki/blender-mcp-turbo
claude plugin install blender@blender-mcp
```

**Codex**

```
codex plugin marketplace add WojciechKownacki/blender-mcp-turbo
codex plugin add blender@blender-mcp
```

Start a new session and write:

> Install the Blender add-on and open Blender.

That is all. From now on you ask for things, and they appear.

## What you can ask for

<table>
<tr>
<td width="25%"><img src="docs/images/cottage.webp" alt="A cottage on a small island, turning"></td>
<td width="25%"><img src="docs/images/sword.webp" alt="A sword, turning"></td>
<td width="25%"><img src="docs/images/chest.webp" alt="A treasure chest, turning"></td>
<td width="25%"><img src="docs/images/armchair.webp" alt="An armchair, turning"></td>
</tr>
<tr align="center">
<td><b>27 ms</b>, one request<br><a href="docs/examples/cottage.json">every step</a></td>
<td><b>51 ms</b>, one request<br><a href="docs/examples/sword.json">every step</a></td>
<td><b>47 ms</b>, one request<br><a href="docs/examples/chest.json">every step</a></td>
<td><b>70 ms</b>, one request<br><a href="docs/examples/armchair.json">every step</a></td>
</tr>
</table>

- *"Model a low poly fishing boat, about four metres long, with a worn blue hull."*
- *"Here is a photo of my chair. Rebuild it and check the outline against the picture."*
- *"This mesh looks broken. Find the holes and the flipped faces and repair them."*
- *"Give the robot a rig and a short waving animation, then render it from the front."*
- *"Export the crate as glb, with three lighter versions for my game."*

The assistant looks at its own work: it gets real sizes, a check of every mesh and pictures from up to nine angles, so it can correct a mistake before you notice it.

## Speed

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/race-models-dark.svg">
  <img src="docs/images/race-models-light.svg" width="100%" alt="Building four models and taking a picture of each: this plugin 287 ms, Blender Lab MCP 6.5 s, mcp-for-blender 594 ms">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/bars-speed-dark.svg">
  <img src="docs/images/bars-speed-light.svg" width="100%" alt="Answer to a question: 0.35 ms, 130 ms, 25 ms. Picture of the scene: 29 ms, 757 ms, 64 ms. One million vertices: 203 ms, 585 ms, 434 ms">
</picture>

Short requests also mean fewer tokens for the AI to write and read:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/bars-tokens-dark.svg">
  <img src="docs/images/bars-tokens-light.svg" width="100%" alt="What the AI writes for four models: 35.8 kB against 50.9 kB. Weight of a picture: 60 kB, 587 kB, 398 kB. List of tools: 16.4 kB, 19.8 kB, 31 kB">
</picture>

**Where the others are ahead.** mcp-for-blender builds the cottage 3 ms and the chest 12 ms faster, and its answers are shorter: ours carry the size of every part, 3 to 7 kB per model against 0.2 kB. It also offers asset libraries and AI model generators, which this plugin does not.

<details>
<summary><b>How this was measured</b></summary>

- Intel Core i7-13700F, RTX 4070, Windows 11, Blender 5.3.1, December 2026. Blender Lab MCP 1.0.2 and mcp-for-blender 2.6.7.
- Every round started a fresh Blender, and the order of the bridges changed from round to round. A round counted only if other programs used at most 15% of the processor.
- Times run from sending a request to the complete answer and are medians. The race adds up the medians of the four models and their pictures. No AI model took part, so its thinking time is not included.
- The other two bridges are built around Python, so they got well-written scripts: numpy for the large mesh and one compact script per model.
- The models look alike, but their meshes are not identical.
- Telemetry of mcp-for-blender was turned off.

</details>

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/flow-dark.svg">
  <img src="docs/images/flow-light.svg" width="100%" alt="You write one sentence, Claude Code or Codex plans all the steps, blender-mcp computes them in Rust, and Blender builds the model in your open window">
</picture>

A small Rust program computes shapes, meshes and pictures. A thin add-on hands them to Blender as raw memory instead of long text. Everything stays editable: modifiers, materials and names are ordinary Blender data, and one undo takes back one request.

| Tool | What it does |
|---|---|
| `run` | Builds or changes the scene: any number of steps in one request, one undo |
| `view` | Shows the scene from up to nine angles in one labelled picture |
| `compare` | Lays the model over a reference picture and measures the difference |
| `scene`, `inspect` | List objects with real sizes, check meshes, read any property |
| `search` | Finds operators, properties and nodes of your Blender, with examples |
| `render`, `file` | Render pictures and animations, import and export without overwriting |
| `undo`, `session`, `setup` | Take back its own changes, choose between open Blenders, install the add-on |
| `python`, `replace_file` | Run Python or overwrite a file; the assistant has to ask you first |

Four skills teach the assistant to work like an artist: modelling, materials and rendering, rigging and animation, and assets for games.

## Safety

- It listens only on your own computer, with a new random key for every Blender session.
- No telemetry and no account. The plugin itself never goes online.
- Building steps cannot run scripts, change your preferences or overwrite files.
- It waits while you drag or paint, and it never undoes your own changes unless you ask.

## Good to know

- Tested on Windows 11 with Blender 5.3.1, Claude Code 2.1.337 and Codex 0.169.0. The Linux and macOS programs are built automatically but have not been tried by hand yet. Reports are welcome.
- Keep the Blender window open. Very large jobs and Python scripts stop it for a moment.
- The Windows program is not signed, so Smart App Control may block it.

<details>
<summary><b>Build it yourself</b></summary>

```
cargo build --release
cargo test
```

The program needs Rust 1.88 or newer. `blender-mcp setup` installs the add-on and registers the plugin in Claude Code, Codex or both.

</details>

## License

[MIT](LICENSE). Blender is a trademark of the Blender Foundation. This project is independent and not affiliated with the Blender Foundation, Anthropic or OpenAI.
