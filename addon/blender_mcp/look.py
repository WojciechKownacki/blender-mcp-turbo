"""Pictures: views of the scene from any side, and finished renders.

Views are drawn off screen by the viewport engine and read straight from the graphics
card, so no file is written and the user's own view does not move.
"""

import contextlib
import glob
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
    """Set properties for a moment. Both ways in the order given: some limit what the next may be."""
    before = {key: getattr(owner, key) for key in values}
    try:
        for key, value in values.items():
            setattr(owner, key, value)
        yield
    finally:
        for key, value in before.items():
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


def _size(value, angles):
    if value is None and angles == ["camera"]:  # the same cut as the render
        render = bpy.context.scene.render
        return 640, max(64, min(MAX_SIDE, round(640 * render.resolution_y / render.resolution_x)))
    if value is None:
        return (640, 480) if len(angles) == 1 else (448, 336)
    width, height = value if isinstance(value, list) and len(value) == 2 else (value, value)
    if not all(isinstance(side, int) and 64 <= side <= MAX_SIDE for side in (width, height)):
        raise ToolError(f"size is [width, height] of one view, each 64 to {MAX_SIDE}")
    return width, height


def _take_keys(params, known, what):
    unknown = next((key for key in params if key not in known), None)
    if unknown:
        raise ToolError(f"unknown key {unknown!r}{nearest(unknown, known)}; {what} takes {', '.join(sorted(known))}")


def _eye(angle, space, low, high, width, height):
    scene = bpy.context.scene
    if angle == "camera":
        if scene.camera is None:
            raise ToolError("the scene has no camera")
        graph = bpy.context.evaluated_depsgraph_get()
        camera = scene.camera.evaluated_get(graph)
        return camera.matrix_world.inverted(), camera.calc_matrix_camera(graph, x=width, y=height)
    if angle == "user":
        return space.region_3d.view_matrix, space.region_3d.window_matrix
    return matrices(angle, low, high, width / height)


def _shoot(angles, objects, size, look, overlay=None, engine=None, isolate=False):
    """One picture per angle with these settings. The settings of the viewport are put back."""
    scene, layer = bpy.context.scene, bpy.context.view_layer
    low, high = scene_bounds(objects)
    keep = {obj.name for obj in objects}
    others = [obj for obj in layer.objects if isolate and obj.visible_get() and obj.name not in keep]
    hidden = [obj for obj in others if obj.type != "LIGHT"]

    def draw():
        space, region = bpy.context.space_data, bpy.context.region
        look["show_xray"] = False
        with (
            changed(space.shading, **look),
            changed(space.overlay, **(overlay or {"show_overlays": False})),
            changed(scene.render, **({"engine": engine} if engine else {})),
        ):
            return [_draw(space, region, *_eye(angle, space, low, high, *size), *size) for angle in angles]

    if bpy.app.background:
        gpu.init()
    try:
        for obj in hidden:
            obj.hide_set(True)
        if hidden:
            layer.update()
        return run_in_editor("VIEW_3D", draw), low, high
    finally:
        for obj in hidden:
            obj.hide_set(False)


def _chosen(params):
    """The objects to show, after going to the frame that was asked for."""
    if params.get("frame") is not None:
        bpy.context.scene.frame_set(params["frame"])
    bpy.context.view_layer.update()
    if params.get("target"):
        return targets(params["target"])
    return [obj for obj in bpy.context.view_layer.objects if obj.visible_get()]


SOLID = {
    "light": "STUDIO",
    "color_type": "MATERIAL",
    "show_cavity": True,
    "show_shadows": False,
    "background_type": "VIEWPORT",
    "background_color": (0.22, 0.22, 0.24),
}
# Everything that the overlay shows besides the mesh itself.
CLUTTER = (
    "show_floor",
    "show_ortho_grid",
    "show_axis_x",
    "show_axis_y",
    "show_axis_z",
    "show_cursor",
    "show_text",
    "show_extras",
    "show_relationship_lines",
    "show_object_origins",
    "show_outline_selected",
    "show_bones",
)


def view(job):
    """Draw the scene from one or more angles into one picture."""
    params = job.params
    _take_keys(params, {"angles", "target", "size", "shading", "wire", "normals", "isolate", "frame"}, "view")
    angles = params.get("angles") or ["persp"]
    angles = angles if isinstance(angles, list) and not isinstance(angles[0], (int, float)) else [angles]
    if len(angles) > MAX_ANGLES:
        raise ToolError(f"at most {MAX_ANGLES} angles fit into one picture")
    shading = params.get("shading", "solid")
    if shading not in SHADINGS:
        raise ToolError(f"shading must be {', '.join(SHADINGS)}")
    width, height = _size(params.get("size"), angles)

    look = {"type": shading.upper()}
    if shading == "solid":
        look |= SOLID
    elif shading == "rendered":
        look |= {"use_scene_lights_render": True, "use_scene_world_render": True}
    wire, normals = bool(params.get("wire")), bool(params.get("normals"))
    overlay = None
    if wire or normals:
        overlay = {"show_overlays": True, "show_wireframes": wire, "show_face_orientation": normals}
        overlay |= {**dict.fromkeys(CLUTTER, False), "wireframe_threshold": 1.0, "wireframe_opacity": 0.6}
    # Cycles would show its first noisy sample; EEVEE draws a finished picture at once.
    engine = "BLENDER_EEVEE" if shading == "rendered" else None

    pictures, low, high = _shoot(
        angles, _chosen(params), (width, height), look, overlay, engine, bool(params.get("isolate"))
    )
    labels = [angle if isinstance(angle, str) else f"{angle[0]:g} {angle[1]:g}" for angle in angles]
    info = {"angles": labels, "min": [number(part) for part in low], "max": [number(part) for part in high]}
    tile = {"width": width, "height": height, "labels": labels if len(labels) > 1 else [], "bottom_up": True}
    return {"info": info, "picture": tile}, b"".join(memoryview(picture).cast("B") for picture in pictures)


# White on black, to be read by the server and not by a person.
MASK = {
    "type": "SOLID",
    "light": "FLAT",
    "color_type": "SINGLE",
    "single_color": (1, 1, 1),
    "show_cavity": False,
    "show_shadows": False,
    "show_object_outline": False,
    "background_type": "VIEWPORT",
    "background_color": (0, 0, 0),
}
COMPARE_SIDE = 512


def compare(job):
    """The outline of the model and the reference picture, for the server to compare."""
    params = job.params
    _take_keys(params, {"reference", "angle", "target", "frame"}, "compare")
    path = params.get("reference")
    if not isinstance(path, str) or not os.path.isfile(path := os.path.abspath(bpy.path.abspath(path))):
        raise ToolError(f"reference: no file at {path}")
    size = (COMPARE_SIDE, COMPARE_SIDE)
    angle = params.get("angle", "front")
    pictures, _, _ = _shoot([angle], _chosen(params), size, dict(MASK), isolate=bool(params.get("target")))
    reference = (np.clip(_shrunk(path, COMPARE_SIDE), 0, 1) * 255 + 0.5).astype(np.uint8)
    result = {
        "outline": {"width": size[0], "height": size[1]},
        "reference": {"width": reference.shape[1], "height": reference.shape[0]},
    }
    return result, bytes(memoryview(pictures[0]).cast("B")) + reference.tobytes()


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


def _shrunk(path, side):
    """A picture file as an array of RGBA rows from the bottom up, at most this many pixels wide."""
    image = bpy.data.images.load(path)
    try:
        width, height = image.size
        if not width or not height:
            raise ToolError(f"{path} is not a picture that Blender can read")
        pixels = np.empty(width * height * 4, np.float32)
        image.pixels.foreach_get(pixels)
        linear = image.is_float
    finally:
        bpy.data.images.remove(image)
    pixels = pixels.reshape(height, width, 4)
    step = max(1, math.ceil(max(width, height) / side))
    height, width = max(1, height // step), max(1, width // step)
    pixels = pixels[: height * step, : width * step].reshape(height, step, width, step, 4).mean(axis=(1, 3))
    if linear:
        pixels[..., :3] = np.clip(pixels[..., :3], 0, None) ** (1 / 2.2)
    return pixels


def _preview(path):
    """The finished file as small RGBA bytes, for the model to look at."""
    pixels = _shrunk(path, PREVIEW_SIDE)
    pixels[..., :3] += (1 - np.clip(pixels[..., 3:], 0, 1)) * 0.2  # transparent parts on dark grey
    pixels = (np.clip(pixels, 0, 1) * 255 + 0.5).astype(np.uint8)
    tile = {"width": pixels.shape[1], "height": pixels.shape[0], "labels": [], "bottom_up": True}
    return tile, pixels.tobytes()


def numbered(path):
    """Files that belong to the picture sequence of this name."""
    stem, extension = os.path.splitext(path)
    return sorted(glob.glob(f"{glob.escape(stem)}[0-9][0-9][0-9][0-9]{glob.escape(extension)}"))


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
    numbers = frames and extension != ".mp4"
    changes = {"filepath": os.path.splitext(path)[0] if numbers else path, "use_file_extension": True}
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
    _take_keys(
        params,
        {"path", "engine", "samples", "resolution", "camera", "frame", "frames", "transparent"},
        "render",
    )
    if scene.camera is None and not params.get("camera"):
        raise ToolError("the scene has no camera; add one with a 'camera' step")
    frames = params.get("frames")
    path = params.get("path")
    path = os.path.abspath(bpy.path.abspath(path)) if path else free_path(".mp4" if frames else ".png")
    pictures = frames and not path.lower().endswith(".mp4")  # numbered: name0001.png, name0002.png
    if written := numbered(path) if pictures else [path] if os.path.exists(path) else []:
        raise ToolError(f"{written[0]} exists; choose another name")
    os.makedirs(os.path.dirname(path), exist_ok=True)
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
    written = numbered(path) if pictures else [path] if os.path.exists(path) else []
    if not written:
        raise ToolError(f"Blender reported success but wrote nothing to {path}")
    if pictures:
        return {"path": written[0], "files": len(written)}
    if path.endswith(".mp4"):
        return {"path": path, "frames": progress.frames}
    tile, picture = _preview(path)
    return {"info": {"path": path}, "picture": tile}, picture
