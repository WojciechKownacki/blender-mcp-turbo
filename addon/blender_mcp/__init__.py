"""Blender MCP: the Blender side of blender-mcp.

A small server on 127.0.0.1 that the blender-mcp program connects to. It starts
with Blender, picks a free port and needs no setup. link.py holds the sockets,
jobs.py the main thread, the other modules the work itself.
"""

import bpy
from bpy.app.handlers import persistent

from . import bake, catalog, code, files, jobs, link, look, render, scene, steps

__version__ = "1.0.2"


def _note_facts():
    jobs.facts = {
        "addon": __version__,
        "blender": bpy.app.version_string,
        "file": bpy.data.filepath,
        "background": bpy.app.background,
    }


@persistent
def _file_saved(*_args):
    _note_facts()


@persistent
def _file_loaded(*_args):
    jobs.data_replaced(file_loaded=True)
    _note_facts()


@persistent
def _history_moved(*_args):
    jobs.data_replaced(file_loaded=False)


jobs.READS.update(
    view=look.view,
    compare=look.compare,
    scene=scene.scene,
    read=scene.read,
    index=catalog.index,
    details=catalog.details,
)
jobs.WRITES.update(
    run=steps.run,
    bake=bake.bake,
    python=code.python,
    render=render.render,
    file=files.file,
    replace_file=files.replace_file,
    undo=files.undo,
)


def start():
    jobs.start()
    link.start()


def stop():
    link.stop()
    jobs.stop()


class BLENDERMCP_OT_toggle(bpy.types.Operator):
    bl_idname = "blendermcp.toggle"
    bl_label = "Allow assistants to connect"
    bl_description = "Start or stop listening for Codex and Claude Code on this computer"

    def execute(self, _context):
        if link.is_running():
            stop()
            return {"FINISHED"}
        try:
            start()
        except OSError as exc:
            self.report({"ERROR"}, f"Cannot start: {exc}")
            return {"CANCELLED"}
        return {"FINISHED"}


class BLENDERMCP_PT_panel(bpy.types.Panel):
    bl_label = "Blender MCP"
    bl_idname = "BLENDERMCP_PT_panel"
    bl_space_type = "VIEW_3D"
    bl_region_type = "UI"
    bl_category = "MCP"

    def draw(self, _context):
        layout = self.layout
        if not link.is_running():
            layout.label(text="Off", icon="UNLINKED")
            layout.operator("blendermcp.toggle", text="Turn on", icon="PLAY")
            return
        names = jobs.client_names()
        if names:
            layout.label(text=f"Connected: {', '.join(names)}", icon="LINKED")
        else:
            layout.label(text="Waiting for Codex or Claude Code", icon="TIME")
        layout.operator("blendermcp.toggle", text="Turn off", icon="PAUSE")


def _serve_command(_arguments):
    """`blender --command blender_mcp`: serve without a window until the process is stopped."""
    if not link.is_running():
        start()
    print(f"blender-mcp: serving on port {link.port()}", flush=True)
    try:
        jobs.serve_in_background(link.is_running)
    except KeyboardInterrupt:
        stop()
    return 0


_classes = (BLENDERMCP_OT_toggle, BLENDERMCP_PT_panel)
_handlers = (
    (bpy.app.handlers.load_post, _file_loaded),
    (bpy.app.handlers.save_post, _file_saved),
    (bpy.app.handlers.undo_post, _history_moved),
    (bpy.app.handlers.redo_post, _history_moved),
)
_command = None


def register():
    global _command
    for cls in _classes:
        bpy.utils.register_class(cls)
    for handlers, function in _handlers:
        handlers.append(function)
    _command = bpy.utils.register_cli_command("blender_mcp", _serve_command)
    if not bpy.app.background:
        try:
            start()
        except OSError as exc:
            print(f"blender-mcp: cannot start: {exc}")
    bpy.app.timers.register(_note_facts, first_interval=0.0)  # bpy.data is not available yet


def unregister():
    stop()
    bpy.utils.unregister_cli_command(_command)
    for handlers, function in _handlers:
        handlers.remove(function)
    for cls in reversed(_classes):
        bpy.utils.unregister_class(cls)
