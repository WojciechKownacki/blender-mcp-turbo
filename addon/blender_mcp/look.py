"""Pictures: views of the scene from any side, and finished renders.

Views are drawn off screen by the viewport engine and read straight from the graphics
card, so no file is written and the user's own view does not move.
"""

import contextlib
import math
import os
import tempfile

import bpy
import gpu
import numpy as np
from mathutils import Matrix, Vector

from . import jobs
from .jobs import ToolError
from .steps import bounds, run_in_editor
from .values import nearest, number, targets

# Direction from the model to the eye. The straight ones are drawn without perspective.
STRAIGHT = {
    "front": (0, -1, 0),
    "back": (0, 1, 0),
    "right": (1, 0, 0),
    "left": (-1, 0, 0),
    "top": (0, 0, 1),
    "bottom": (0, 0, -1),
}
OBLIQUE = {
    "persp": (0.75, -1, 0.6),
    "persp_left": (-0.75, -1, 0.6),
    "persp_back": (-0.75, 1, 0.6),
    "persp_low": (0.75, -1, -0.35),
}
FIELD_OF_VIEW = math.radians(35)
MARGIN = 1.08
MAX_SIDE = 2048
MAX_ANGLES = 9
SHADINGS = ("solid", "material", "rendered")


@contextlib.contextmanager
def changed(owner, **values):
    """Set properties for a moment."""
    before = {key: getattr(owner, key) for key in values}
    try:
        for key, value in values.items():
            setattr(owner, key, value)
        yield
    finally:
        for key, value in reversed(before.items()):
            setattr(owner, key, value)


def scene_bounds(objects):
    graph = bpy.context.evaluated_depsgraph_get()
    found = [bounds(obj.evaluated_get(graph)) for obj in objects]
    corners = [corner for pair in found if pair for corner in pair]
    if not corners:
        return Vector((-1, -1, -1)), Vector((1, 1, 1))
    return Vector(map(min, zip(*corners))), Vector(map(max, zip(*corners)))


def _perspective(aspect, near, far):
    focal = 1 / math.tan(FIELD_OF_VIEW / 2)
    return Matrix(
        (
            (focal / aspect, 0, 0, 0),
            (0, focal, 0, 0),
            (0, 0, (far + near) / (near - far), 2 * far * near / (near - far)),
            (0, 0, -1, 0),
        )
    )


def _flat(half_width, half_height, near, far):
    return Matrix(
        (
            (1 / half_width, 0, 0, 0),
            (0, 1 / half_height, 0, 0),
            (0, 0, 2 / (near - far), (far + near) / (near - far)),
            (0, 0, 0, 1),
        )
    )


def matrices(angle, low, high, aspect):
    """View and projection that show the whole box from this angle."""
    straight = isinstance(angle, str) and angle in STRAIGHT
    if isinstance(angle, str):
        names = {**STRAIGHT, **OBLIQUE}
        if angle not in names:
            known = [*names, "camera", "user"]
            raise ToolError(
                f"no angle {angle!r}{nearest(angle, known)}; use {', '.join(known)} or [azimuth, elevation]"
            )
        direction = Vector(names[angle]).normalized()
    elif isinstance(angle, list) and len(angle) == 2:
        around, up = math.radians(angle[0]), math.radians(max(-90, min(90, angle[1])))
        direction = Vector((math.sin(around) * math.cos(up), -math.cos(around) * math.cos(up), math.sin(up)))
    else:
        raise ToolError("an angle is a name or [azimuth, elevation] in degrees; [0, 0] looks from the front")
    middle = (low + high) / 2
    turn = direction.to_track_quat("Z", "Y").to_matrix()
    corners = [Vector((x, y, z)) - middle for x in (low.x, high.x) for y in (low.y, high.y) for z in (low.z, high.z)]
    seen = [turn.transposed() @ corner for corner in corners]
    radius = max((high - low).length / 2, 1e-4)
    if straight:
        half = max(max(abs(p.y) for p in seen), max(abs(p.x) for p in seen) / aspect, 1e-4) * MARGIN
        distance = radius * 3
        projection = _flat(half * aspect, half, radius * 0.01, radius * 200)
    else:
        slope = math.tan(FIELD_OF_VIEW / 2) / MARGIN
        distance = max(p.z + max(abs(p.y), abs(p.x) / aspect) / slope for p in seen)
        projection = _perspective(aspect, distance * 0.01, distance * 200)
    eye = Matrix.Translation(middle + direction * distance) @ turn.to_4x4()
    return eye.inverted(), projection


def _draw(space, region, view, projection, width, height):
    screen = gpu.types.GPUOffScreen(width, height, format="RGBA8")
    try:
        screen.draw_view3d(
            bpy.context.scene, bpy.context.view_layer, space, region, view, projection, do_color_management=True
        )
        return screen.texture_color.read()
    finally:
        screen.free()


def _size(value, count):
    if value is None:
        return (640, 480) if count == 1 else (448, 336)
    width, height = value if isinstance(value, list) and len(value) == 2 else (value, value)
    if not all(isinstance(side, int) and 64 <= side <= MAX_SIDE for side in (width, height)):
        raise ToolError(f"size is [width, height] of one view, each 64 to {MAX_SIDE}")
    return width, height


def view(job):
    """Draw the scene from one or more angles into one picture."""
    known = {"angles", "target", "size", "shading", "wire", "normals", "isolate", "frame"}
    unknown = next((key for key in job.params if key not in known), None)
    if unknown:
        raise ToolError(f"unknown key {unknown!r}{nearest(unknown, known)}; view takes {', '.join(sorted(known))}")
    angles = job.params.get("angles") or ["persp"]
    angles = angles if isinstance(angles, list) and not isinstance(angles[0], (int, float)) else [angles]
    if len(angles) > MAX_ANGLES:
        raise ToolError(f"at most {MAX_ANGLES} angles fit into one picture")
    shading = job.params.get("shading", "solid")
    if shading not in SHADINGS:
        raise ToolError(f"shading must be {', '.join(SHADINGS)}")
    width, height = _size(job.params.get("size"), len(angles))
    if bpy.app.background:
        gpu.init()

    scene, layer = bpy.context.scene, bpy.context.view_layer
    if job.params.get("frame") is not None:
        scene.frame_set(job.params["frame"])
    layer.update()
    if job.params.get("target"):
        shown = targets(job.params["target"])
    else:
        shown = [obj for obj in layer.objects if obj.visible_get()]
    low, high = scene_bounds(shown)
    hidden = []
    if job.params.get("isolate"):
        keep = {obj.name for obj in shown}
        hidden = [obj for obj in layer.objects if obj.visible_get() and obj.name not in keep and obj.type != "LIGHT"]

    def draw():
        space, region = bpy.context.space_data, bpy.context.region
        pictures = []
        for angle in angles:
            if angle == "camera":
                if scene.camera is None:
                    raise ToolError("the scene has no camera")
                camera = scene.camera.evaluated_get(bpy.context.evaluated_depsgraph_get())
                eye = camera.matrix_world.inverted()
                graph = bpy.context.evaluated_depsgraph_get()
                projection = camera.calc_matrix_camera(graph, x=width, y=height)
            elif angle == "user":
                eye, projection = space.region_3d.view_matrix, space.region_3d.window_matrix
            else:
                eye, projection = matrices(angle, low, high, width / height)
            pictures.append(_draw(space, region, eye, projection, width, height))
        return pictures

    wire, normals = bool(job.params.get("wire")), bool(job.params.get("normals"))

    def draw_with_settings():
        space = bpy.context.space_data
        look = {"type": shading.upper(), "show_xray": False}
        if shading == "solid":
            look |= {"light": "STUDIO", "color_type": "MATERIAL", "show_cavity": True, "show_shadows": False}
            look |= {"background_type": "VIEWPORT", "background_color": (0.22, 0.22, 0.24)}
        elif shading == "rendered":
            look |= {"use_scene_lights_render": True, "use_scene_world_render": True}
        overlay = {"show_overlays": wire or normals, "show_wireframes": wire, "show_face_orientation": normals}
        if wire or normals:
            overlay |= dict.fromkeys(
                (
                    "show_floor",
                    "show_ortho_grid",
                    "show_axis_x",
                    "show_axis_y",
                    "show_axis_z",
                    "show_cursor",
                    "show_text",
                )
                + (
                    "show_extras",
                    "show_relationship_lines",
                    "show_object_origins",
                    "show_outline_selected",
                    "show_bones",
                ),
                False,
            )
            overlay |= {"wireframe_threshold": 1.0, "wireframe_opacity": 0.6}
        # Cycles would show its first noisy sample; EEVEE draws a finished picture at once.
        engine = {"engine": "BLENDER_EEVEE"} if shading == "rendered" and scene.render.engine != "BLENDER_EEVEE" else {}
        with changed(space.shading, **look), changed(space.overlay, **overlay), changed(scene.render, **engine):
            return draw()

    try:
        for obj in hidden:
            obj.hide_set(True)
        pictures = run_in_editor("VIEW_3D", draw_with_settings)
    finally:
        for obj in hidden:
            obj.hide_set(False)
    labels = [angle if isinstance(angle, str) else f"{angle[0]:g} {angle[1]:g}" for angle in angles]
    info = {
        "angles": labels,
        "min": [number(part) for part in low],
        "max": [number(part) for part in high],
    }
    tile = {"width": width, "height": height, "labels": labels if len(labels) > 1 else [], "bottom_up": True}
    return {"info": info, "picture": tile}, b"".join(memoryview(picture).cast("B") for picture in pictures)


# --- rendering --------------------------------------------------------------------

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


def free_path(wanted):
    """The first unused name of the form name_0001.png in the folder for renders."""
    folder = os.path.dirname(bpy.data.filepath)
    folder = os.path.join(folder, "renders") if folder else os.path.join(tempfile.gettempdir(), "blender-mcp")
    os.makedirs(folder, exist_ok=True)
    stem = os.path.splitext(os.path.basename(bpy.data.filepath))[0] or "render"
    index = 1
    while os.path.exists(path := os.path.join(folder, f"{stem}_{index:04d}{wanted}")):
        index += 1
    return path


def _preview(path):
    """The finished file as small RGBA bytes, for the model to look at."""
    image = bpy.data.images.load(path)
    try:
        width, height = image.size
        pixels = np.empty(width * height * 4, np.float32)
        image.pixels.foreach_get(pixels)
        linear = image.is_float
    finally:
        bpy.data.images.remove(image)
    pixels = pixels.reshape(height, width, 4)
    step = max(1, math.ceil(max(width, height) / PREVIEW_SIDE))
    height, width = height // step * step, width // step * step
    pixels = pixels[:height, :width].reshape(height // step, step, width // step, step, 4).mean(axis=(1, 3))
    if linear:
        pixels[..., :3] = np.clip(pixels[..., :3], 0, None) ** (1 / 2.2)
    pixels[..., :3] += (1 - np.clip(pixels[..., 3:], 0, 1)) * 0.2  # transparent parts on dark grey
    pixels = (np.clip(pixels, 0, 1) * 255 + 0.5).astype(np.uint8)
    tile = {"width": pixels.shape[1], "height": pixels.shape[0], "labels": [], "bottom_up": True}
    return tile, pixels.tobytes()


class _Progress:
    """Follows one render through Blender's handlers."""

    def __init__(self):
        self.done = self.cancelled = False
        self.frames = 0
        app = bpy.app.handlers
        self._hooks = (
            (app.render_complete, self._complete),
            (app.render_cancel, self._cancel),
            (app.render_write, self._write),
        )
        for handlers, function in self._hooks:
            handlers.append(function)

    def _complete(self, *_args):
        self.done = True

    def _cancel(self, *_args):
        self.done = self.cancelled = True

    def _write(self, *_args):
        self.frames += 1

    def close(self):
        for handlers, function in self._hooks:
            handlers.remove(function)


def _settings(scene, params, path, frames):
    """Pairs of (owner, values) that differ from the scene for this render only."""
    render, image = scene.render, scene.render.image_settings
    extension = os.path.splitext(path)[1].lower()
    changes = {"filepath": path, "use_file_extension": True}
    kind = {}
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
    yield render, changes
    yield image, kind
    if extension == ".mp4":
        yield render.ffmpeg, {"format": "MPEG4", "codec": "H264", "constant_rate_factor": "HIGH"}
    if params.get("samples"):
        engine = changes.get("engine", render.engine)
        if engine == "CYCLES":
            yield scene.cycles, {"samples": params["samples"]}
        elif engine == "BLENDER_EEVEE":
            yield scene.eevee, {"taa_render_samples": params["samples"]}
    own = {}
    if params.get("camera"):
        own["camera"] = targets(params["camera"], "CAMERA")[0]
    if frames:
        own["frame_start"], own["frame_end"] = frames
    yield scene, own
    if not bpy.app.background:
        yield bpy.context.preferences.view, {"render_display_type": "NONE"}


def render(job):
    """Render to a file while the window stays usable. Settings last for this render only."""
    params, scene = job.params, bpy.context.scene
    known = {"path", "engine", "samples", "resolution", "camera", "frame", "frames", "transparent"}
    unknown = next((key for key in params if key not in known), None)
    if unknown:
        raise ToolError(f"unknown key {unknown!r}{nearest(unknown, known)}; render takes {', '.join(sorted(known))}")
    if scene.camera is None and not params.get("camera"):
        raise ToolError("the scene has no camera; add one with a 'camera' step")
    frames = params.get("frames")
    path = params.get("path")
    path = os.path.abspath(bpy.path.abspath(path)) if path else free_path(".mp4" if frames else ".png")
    if os.path.exists(path):
        raise ToolError(f"{path} exists; choose another name")
    if params.get("frame") is not None:
        scene.frame_set(params["frame"])

    preferences_dirty = bpy.context.preferences.is_dirty
    progress, opened = _Progress(), []

    def finish():
        progress.close()
        for manager in reversed(opened):
            manager.__exit__(None, None, None)
        bpy.context.preferences.is_dirty = preferences_dirty

    try:
        for owner, values in _settings(scene, params, path, frames):
            manager = changed(owner, **values)
            manager.__enter__()
            opened.append(manager)
        how = "EXEC_DEFAULT" if bpy.app.background else "INVOKE_DEFAULT"
        started = run_in_editor(
            "VIEW_3D", lambda: bpy.ops.render.render(how, write_still=not frames, animation=bool(frames))
        )
        if "CANCELLED" in started:
            raise ToolError("Blender refused to render")
        while not progress.done and not bpy.app.background:
            if frames:
                job.progress = (progress.frames, frames[1] - frames[0] + 1)
            yield jobs.WAITING
        if progress.cancelled:
            raise ToolError("the render was cancelled in Blender")
    except GeneratorExit:
        # The client gave up, but Blender cannot stop a render from outside. It still reads
        # these settings when it writes the file, so they go back only after it has finished.
        def later():
            if not progress.done:
                return 0.5
            finish()
            return None

        bpy.app.timers.register(later, persistent=True)
        raise
    except BaseException:
        finish()
        raise
    finish()
    if not os.path.exists(path):
        folder, name = os.path.split(path)
        stem = os.path.splitext(name)[0]
        files = sorted(item for item in os.listdir(folder) if item.startswith(stem))
        if not files:
            raise ToolError(f"Blender reported success but wrote nothing to {path}")
        return {"path": os.path.join(folder, files[0]), "files": len(files)}
    if path.endswith(".mp4"):
        return {"path": path, "frames": progress.frames}
    tile, picture = _preview(path)
    return {"info": {"path": path}, "picture": tile}, picture
