"""Finished renders: one picture in the open window, an animation in a second Blender.

The second one has no window and works on a copy of the scene. A long series neither slows
down the user's Blender nor takes it along if the graphics driver fails.
"""

import contextlib
import glob
import json
import os
import shutil
import subprocess
import tempfile
import time

import bpy
import numpy as np

from . import jobs
from .jobs import ToolError
from .look import changed, shrunk, take_keys
from .steps import run_in_editor
from .values import targets

FORMATS = {
    ".png": "PNG",
    ".jpg": "JPEG",
    ".jpeg": "JPEG",
    ".webp": "WEBP",
    ".exr": "OPEN_EXR",
    ".tif": "TIFF",
    ".tiff": "TIFF",
    ".hdr": "HDR",
    ".bmp": "BMP",
    ".avif": "AVIF",
}
PREVIEW_SIDE = 768
# Blender writes these into every picture. Whoever gets it would learn the user's name and folders.
PRIVATE = dict.fromkeys(("use_stamp_filename", "use_stamp_hostname", "use_stamp_memory"), False)


def free_path(extension):
    """The first unused name of the form name_0001.png in the folder for renders."""
    folder = os.path.dirname(bpy.data.filepath)
    folder = os.path.join(folder, "renders") if folder else os.path.join(tempfile.gettempdir(), "blender-mcp")
    os.makedirs(folder, exist_ok=True)
    stem = os.path.splitext(os.path.basename(bpy.data.filepath))[0] or "render"
    index = 1
    while os.path.exists(path := os.path.join(folder, f"{stem}_{index:04d}{extension}")):
        index += 1
    return path


def numbered(path):
    """Files that belong to the picture sequence of this name."""
    stem, extension = os.path.splitext(path)
    return sorted(glob.glob(f"{glob.escape(stem)}[0-9][0-9][0-9][0-9]{glob.escape(extension)}"))


def _preview(path):
    """The finished file as small RGBA bytes, for the model to look at."""
    pixels = shrunk(path, PREVIEW_SIDE)
    pixels[..., :3] += (1 - np.clip(pixels[..., 3:], 0, 1)) * 0.2  # transparent parts on dark grey
    pixels = (np.clip(pixels, 0, 1) * 255 + 0.5).astype(np.uint8)
    tile = {"width": pixels.shape[1], "height": pixels.shape[0], "labels": [], "bottom_up": True}
    return tile, pixels.tobytes()


def _settings(params, path, frames):
    """Triples of (owner, name, value) that differ from the scene for this render only."""
    scene = bpy.context.scene
    render, image = scene.render, scene.render.image_settings
    extension = os.path.splitext(path)[1].lower()
    numbers = frames and extension != ".mp4"
    changes = {"filepath": os.path.splitext(path)[0] if numbers else path, "use_file_extension": True, **PRIVATE}
    if frames and extension == ".mp4":
        kind = {"media_type": "VIDEO", "file_format": "FFMPEG"}
    elif extension in FORMATS:
        kind = {"media_type": "IMAGE", "file_format": FORMATS[extension]}
    else:
        raise ToolError(f"cannot render to {extension or 'a file without extension'}; use {', '.join(FORMATS)} or .mp4")
    if params.get("resolution"):
        changes["resolution_x"], changes["resolution_y"] = params["resolution"]
        changes["resolution_percentage"] = 100
    if "transparent" in params:
        changes["film_transparent"] = params["transparent"]
        if FORMATS.get(extension) in {"PNG", "WEBP", "OPEN_EXR", "TIFF"}:
            kind["color_mode"] = "RGBA" if params["transparent"] else "RGB"
    if params.get("engine"):
        changes["engine"] = {"EEVEE": "BLENDER_EEVEE", "WORKBENCH": "BLENDER_WORKBENCH"}.get(
            params["engine"].upper(), params["engine"].upper()
        )
    groups = [(render, changes), (image, kind)]
    if extension == ".mp4":
        groups.append((render.ffmpeg, {"format": "MPEG4", "codec": "H264", "constant_rate_factor": "HIGH"}))
    if params.get("samples"):
        engine = changes.get("engine", render.engine)
        if engine == "CYCLES":
            groups.append((scene.cycles, {"samples": params["samples"]}))
        elif engine == "BLENDER_EEVEE":
            groups.append((scene.eevee, {"taa_render_samples": params["samples"]}))
    if params.get("camera"):
        groups.append((scene, {"camera": targets(params["camera"], "CAMERA")[0]}))
    if frames:
        groups.append((scene, {"frame_start": frames[0], "frame_end": frames[1], "frame_step": 1}))
    return [(owner, name, value) for owner, values in groups for name, value in values.items()]


class _Borrowed:
    """The scene's settings and its frame, changed for one render.

    Not a context manager made from a generator: Python also finishes a forgotten generator, and
    after undo or opening a file that would write to memory that Blender has freed.
    """

    def __init__(self, params, path, frames):
        scene, frame = bpy.context.scene, params.get("frame")
        values, image = _settings(params, path, frames), scene.render.image_settings
        self._epoch = jobs.epoch
        self._before = [(owner, name, getattr(owner, name)) for owner, name, _ in values]
        # Blender changes these together with the file type.
        self._before += [(image, name, getattr(image, name)) for name in ("color_mode", "color_depth")]
        self._frame = scene.frame_current if frame is not None and not frames else None
        try:
            if self._frame is not None:
                scene.frame_set(frame)
            for owner, name, value in values:
                setattr(owner, name, value)
        except BaseException:
            self.give_back()
            raise

    def give_back(self):
        if self._epoch != jobs.epoch:
            return
        for owner, name, value in self._before:  # not backwards: some limit what the next may be
            setattr(owner, name, value)
        if self._frame is not None:
            bpy.context.scene.frame_set(self._frame)


def render(job):
    """Render to a file. The settings last for this render only."""
    params = job.params
    take_keys(
        params,
        {"path", "engine", "samples", "resolution", "camera", "frame", "frames", "transparent"},
        "render",
    )
    if bpy.context.scene.camera is None and not params.get("camera"):
        raise ToolError("the scene has no camera; add one with a 'camera' step")
    frames = params.get("frames")
    if frames and not (len(frames) == 2 and frames[0] <= frames[1]):
        raise ToolError("frames is [first, last]")
    path = params.get("path")
    path = os.path.abspath(bpy.path.abspath(path)) if path else free_path(".mp4" if frames else ".png")
    pictures = frames and not path.lower().endswith(".mp4")  # numbered: name0001.png, name0002.png
    if written := numbered(path) if pictures else [path] if os.path.exists(path) else []:
        raise ToolError(f"{written[0]} exists; choose another name")
    os.makedirs(os.path.dirname(path), exist_ok=True)

    until = time.perf_counter() + jobs.USER_PATIENCE
    while bpy.app.is_job_running("RENDER"):  # of the user, or of a client that has given up
        if time.perf_counter() > until:
            raise ToolError("Blender is busy with another render; wait for it or stop it in Blender with Esc")
        yield jobs.WAITING
    _tidy()
    if frames:
        return (yield from _animation(job, path, frames))
    yield from _picture(job, params, path)
    if not os.path.exists(path):
        raise ToolError(f"Blender reported success but wrote nothing to {path}")
    tile, picture = _preview(path)
    return {"info": {"path": path}, "picture": tile}, picture


# --- one picture ------------------------------------------------------------------


def _tidy():
    """Blender cannot stop a render from outside, and it reads the settings until it is done."""
    if bpy.app.is_job_running("RENDER"):
        return 0.5
    while jobs.unsettled:
        jobs.unsettled.pop()()
    return None


class _Ending:
    """Learns from Blender's handlers how a render ends."""

    def __init__(self):
        self.done = self.cancelled = False
        handlers = bpy.app.handlers
        self._hooks = ((handlers.render_complete, self._complete), (handlers.render_cancel, self._cancel))
        for functions, function in self._hooks:
            functions.append(function)

    def _complete(self, *_args):
        self.done = True

    def _cancel(self, *_args):
        self.done = self.cancelled = True

    def close(self):
        for functions, function in self._hooks:
            if function in functions:  # opening a file empties the lists
                functions.remove(function)


def _start():
    preferences = bpy.context.preferences
    how, dirty = "EXEC_DEFAULT" if bpy.app.background else "INVOKE_DEFAULT", preferences.is_dirty
    with changed(preferences.view, render_display_type="NONE"):  # no window for the result
        started = run_in_editor("VIEW_3D", lambda: bpy.ops.render.render(how, write_still=True))
    preferences.is_dirty = dirty
    if "CANCELLED" in started:
        raise ToolError("Blender refused to render")


def _picture(job, params, path):
    """Render the current frame, or another, while the window stays usable.

    Blender does not say how far a picture is. The client hears how many seconds it has run (a total
    of 0), which keeps a client that waits only while it hears something from giving up on a long one.
    """
    borrowed, ending, began = _Borrowed(params, path, None), _Ending(), time.perf_counter()

    def finish():
        ending.close()
        borrowed.give_back()

    try:
        _start()
        # The handlers are called while the render still frees its part of the graphics card.
        # Drawing or rendering again before its job has ended makes Blender crash.
        while not ending.done or bpy.app.is_job_running("RENDER"):
            job.progress = (int(time.perf_counter() - began), 0)
            yield jobs.WAITING
    except GeneratorExit:
        jobs.unsettled.append(finish)
        bpy.app.timers.register(_tidy, persistent=True)
        raise
    except BaseException:
        finish()
        raise
    finish()
    if ending.cancelled:
        raise ToolError("the render was cancelled in Blender")


# --- an animation -----------------------------------------------------------------


def _save_copy(job, path, frames, folder):
    """Write the scene with these settings, and what a .blend file leaves out, into the folder."""
    copy, borrowed = os.path.join(folder, "scene.blend"), _Borrowed(job.params, path, frames)
    try:
        run_in_editor("VIEW_3D", lambda: bpy.ops.wm.save_as_mainfile(filepath=copy, copy=True, compress=False))
    finally:
        borrowed.give_back()
    painted = {}  # pixels that were never saved or packed
    for image in bpy.data.images:
        if image.is_dirty and image.source in {"FILE", "GENERATED"}:
            pixels = np.empty(len(image.pixels), np.float32)
            image.pixels.foreach_get(pixels)
            painted[image.name] = f"{len(painted)}.npy"
            np.save(os.path.join(folder, painted[image.name]), pixels.reshape(*image.size, -1))
    with open(os.path.join(folder, "painted.json"), "w", encoding="utf-8") as file:
        json.dump(painted, file)
    return copy


def second_blender(copy, folder, script="render_frames.py"):
    """Open the copy in a Blender without a window that runs `script`; it ends when this Blender ends."""
    allowed = bpy.context.preferences.filepaths.use_scripts_auto_execute and not bpy.app.autoexec_fail
    script = os.path.join(os.path.dirname(__file__), script)
    return subprocess.Popen(
        [
            bpy.app.binary_path,
            "--background",
            "--enable-autoexec" if allowed else "--disable-autoexec",
            copy,
            "--python",
            script,
            "--",
            folder,
        ],
        stdin=subprocess.PIPE,  # it ends when this Blender does, and then the other one ends too
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
    )


def _animation(job, path, frames):
    """Render frames in a second Blender, from a copy of the scene as it is now."""
    total, film = frames[1] - frames[0] + 1, path.lower().endswith(".mp4")
    folder = tempfile.mkdtemp(prefix="blender-mcp-")
    counter, report = os.path.join(folder, "frames"), os.path.join(folder, "report.json")
    blender, result = None, None

    def finished():
        return os.path.getsize(counter) if os.path.exists(counter) else 0

    try:
        blender = second_blender(_save_copy(job, path, frames, folder), folder)
        while blender.poll() is None:
            job.progress = (finished(), total)
            yield jobs.WAITING
        if not os.path.exists(report):
            raise ToolError(f"the second Blender ended with code {blender.returncode} after {finished()} frames")
        with open(report, encoding="utf-8") as file:
            said = json.load(file)
        if "problem" in said:
            raise ToolError(f"{said['problem']} (after {finished()} frames)")
        result = said
    finally:
        if blender:
            blender.kill()
            blender.communicate()
        if result is None:  # half a film cannot be played, and neither can half a picture be opened
            for unfinished in [path] if film else numbered(path)[finished() :]:
                with contextlib.suppress(OSError):
                    os.remove(unfinished)
        shutil.rmtree(folder, ignore_errors=True)
    if film:
        return {"path": path, "frames": total, **result}
    return {"path": numbered(path)[0], "files": total, **result}
