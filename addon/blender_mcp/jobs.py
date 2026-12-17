"""Runs client requests on Blender's main thread.

Socket threads queue requests; `pump`, a bpy.app.timers callback, executes them.
Handlers that take long are generators: they yield between steps, and the pump hands
control back to Blender after a short time slice, so the window keeps drawing and a
request can be cancelled halfway. One writing request runs at a time, in order of
arrival. Reading requests may overtake a writing request that takes long.
"""

import collections
import contextlib
import ctypes
import inspect
import threading
import time
import traceback

import bpy

from . import waker

WAIT = 0.005  # longest wait in one tick; Blender would have slept as long
LINGER = 0.002  # after serving a request, wait this long for the next one before redrawing
SLICE = (0.003, 0.003)  # shortest and longest time one tick may work before Blender redraws
ATTENTIVE = 600.0  # seconds after the last request during which the pump waits for the next
REST = 0.05  # timer interval with a client that has been silent for longer than that
EMPTY = 0.2  # timer interval without any client
OVERTAKE = 0.25  # a writing request older than this lets reading requests pass
UNDO_DELAY = 0.2  # a change gets its undo step once no other writing request has followed for this long
USER_PATIENCE = 20.0  # longest wait for the user to finish dragging or painting

WAITING = object()  # a handler yields this when it waits for Blender, for a render for example

READS = {}  # method -> handler(job)
WRITES = {}
UNDOABLE = {"run", "python", "file", "bake"}  # the writing methods that change the scene
DRAWING = {
    "view",
    "compare",
}  # the reading methods that draw with the graphics card, and so cannot go on during a render

history = []  # undo steps made here that can be taken back: (owner, label, mark of the user's work)
undone = []  # the same steps after undo, for redo
unsettled = []  # put the scene's settings back, once Blender has finished a render that the client gave up

facts = {}  # shown to clients when they connect; written by the main thread only
epoch = 0  # grows when undo or opening a file invalidates every reference to Blender's data


class ToolError(Exception):
    """An expected failure. `data` is merged into the error reply."""

    def __init__(self, message, **data):
        super().__init__(message)
        self.data = data


class Interrupted(BaseException):
    """Raised inside running Python code to stop it. Not an Exception, so code cannot swallow it easily."""


class Job:
    __slots__ = (
        "client",
        "id",
        "method",
        "params",
        "body",
        "steps",
        "arrived",
        "started",
        "cancelled",
        "progress",
        "reported",
        "blocked",
        "waiting",
        "unchanged",
    )

    def __init__(self, client, header, body):
        self.client = client
        self.id = header.get("id")
        self.method = header.get("method")
        self.params = header.get("params") or {}
        self.body = body
        self.steps = None  # the running generator
        self.arrived = time.perf_counter()
        self.started = None
        self.cancelled = False
        self.progress = self.reported = None  # (done, total), sent to the client between slices
        self.blocked = None  # since when the user has been in the way
        self.waiting = False  # it has nothing to do until Blender or another process moves on
        self.unchanged = False  # it ran and left the scene as it was, so it needs no undo step


_inbox = collections.deque()  # filled by socket threads
_reads = collections.deque()
_writes = collections.deque()
_clients = set()
_waker = None
_last_request = 0.0
_last_tick = 0.0
_tick_ended = 0.0
_current = None  # the job whose code is on the stack right now
_idle = False  # the last job to run is waiting, so the pump must not hurry
_guard = threading.Lock()  # protects _interruptible
_interruptible = None
_interrupt_reason = None
_main_thread = 0
_unsaved_undo = None  # (owner, label, time) of a change that has no undo step yet
_failures = 0


# --- called from socket threads ------------------------------------------------------


def client_joined(client):
    _clients.add(client)
    _waker.wake()


def client_left(client):
    _clients.discard(client)
    for job in [*_inbox, *_reads, *_writes]:
        if job.client is client:
            job.cancelled = True
    interrupt(lambda job: job.client is client, "the client disconnected")


def client_count():
    return len(_clients)


def client_names():
    return sorted({client.name for client in _clients})


def drop_clients():
    for client in list(_clients):
        client.close()


def submit(client, header, body):
    _inbox.append(Job(client, header, body))
    _waker.wake()


def cancel(client, request_id):
    for job in [*_inbox, *_reads, *_writes]:
        if job.client is client and job.id == request_id:
            job.cancelled = True
    interrupt(lambda job: job.client is client and job.id == request_id, "cancelled")


def health():
    """What the main thread is doing, for a client that wonders why there is no answer yet."""
    job = _current or next(iter(_writes), None)
    return {
        "silent": round(time.perf_counter() - _last_tick, 3),
        "running": None if job is None or job.started is None else job.id,
        "queued": len(_inbox) + len(_reads) + len(_writes),
    }


def interrupt(matches, reason):
    """Stop the Python code of a running job, if there is any and it belongs to a matching job."""
    global _interrupt_reason
    with _guard:
        if _interruptible is not None and matches(_interruptible):
            _interrupt_reason = reason
            ctypes.pythonapi.PyThreadState_SetAsyncExc(ctypes.c_ulong(_main_thread), ctypes.py_object(Interrupted))


class interruptible:
    """While active, `interrupt` may raise Interrupted in the main thread. Turns it into a ToolError."""

    def __init__(self, job):
        self.job = job

    def __enter__(self):
        global _interruptible, _interrupt_reason
        with _guard:
            _interruptible, _interrupt_reason = self.job, None

    def __exit__(self, kind, value, tb):
        global _interruptible
        with _guard:
            _interruptible = None
            reason = _interrupt_reason
            if reason and kind is not Interrupted:  # requested, but not delivered yet: withdraw it
                ctypes.pythonapi.PyThreadState_SetAsyncExc(ctypes.c_ulong(_main_thread), None)
        if kind is Interrupted:
            raise ToolError(f"stopped: {reason}. Changes made before that point remain") from None
        return False


# --- main thread ---------------------------------------------------------------------


def _finish(job, ok, value):
    if job.cancelled or not job.client.alive:
        return
    body = b""
    if ok and isinstance(value, tuple):
        value, body = value
    job.client.send({"id": job.id, "ok": ok, "result" if ok else "error": value}, body)


def _in_window():
    """Timers run without a window, and much of bpy.context is missing then."""
    windows = bpy.context.window_manager.windows
    return bpy.context.temp_override(window=windows[0]) if windows else contextlib.nullcontext()


def _advance(job):
    """Run the job up to its next pause. Return True when it is finished."""
    global _current
    _current = job
    try:
        if job.steps is None:
            job.started = time.perf_counter()
            handler = READS.get(job.method) or WRITES.get(job.method)
            if handler is None:
                raise ToolError(f"unknown method {job.method!r}; the add-on and the server differ in version")
            if job.method in WRITES and _unsaved_undo and (_unsaved_undo[0] != job.client.owner or not unsettled):
                save_undo()  # every request has an undo step of its own, and so has every client
            with _in_window():
                value = handler(job)
            if not inspect.isgenerator(value):
                _finish(job, True, value)
                return True
            job.steps = value
        with _in_window():
            job.waiting = next(job.steps) is WAITING
        return False
    except StopIteration as stop:
        _finish(job, True, stop.value)
    except ToolError as exc:
        _finish(job, False, {"message": str(exc), **exc.data})
    except Exception as exc:
        where = traceback.extract_tb(exc.__traceback__)[-1]
        message = f"{type(exc).__name__}: {str(exc).strip()}"
        _finish(job, False, {"message": message, "where": f"{where.name}:{where.lineno}"})
    finally:
        _current = None
    return True


def _sort_inbox():
    while _inbox:
        job = _inbox.popleft()
        (_reads if job.method in READS else _writes).append(job)


def interactive_operators(everything=False):
    """Operators that follow the mouse right now, such as a drag, a brush stroke or the knife.

    They hold on to the data they started with. Changing it under them, or loading a file, can
    crash Blender. Add-ons keep harmless ones running all the time, so those do not count, and
    neither do moving the view and rendering, unless `everything` from Blender itself is asked for.
    A finished render stays in Blender's list until the mouse moves, so there the job decides.
    """
    harmless = () if everything else ("VIEW3D_OT_", "VIEW2D_OT_")
    if not everything or not bpy.app.is_job_running("RENDER"):
        harmless += ("RENDER_OT_",)
    found = []
    for window in bpy.context.window_manager.windows:
        for operator in window.modal_operators:
            name = operator.bl_idname
            module = getattr(getattr(bpy.types, name, None), "__module__", "bpy.types")
            if module.partition(".")[0] not in {"bpy", "bpy_types", "bl_operators"}:
                continue
            if not name.startswith(harmless):
                found.append(name)
    return found


def _give_up(job):
    """End a job that was started, or not started yet."""
    if job.steps is not None:
        with _in_window():
            job.steps.close()
        _mark_changed(job)


def _wait_for_user(job):
    """True while a change has to wait. Gives up after a while and says why."""
    busy = interactive_operators()
    if _render_in_the_way(job):
        busy.append("a render")
    if unsettled and _unsaved_undo and (job.method == "undo" or job.client.owner != _unsaved_undo[0]):
        busy.append("a cancelled render")  # the undo step that is due now would keep its settings
    if not busy or job.waiting:  # a waiting job changes nothing
        job.blocked = None
        return False
    now = time.perf_counter()
    job.blocked = job.blocked or now
    if now - job.blocked > USER_PATIENCE:
        _writes.remove(job)
        _give_up(job)
        message = f"Blender is in the middle of {busy[0]}; ask the user to finish it or to press Esc"
        _finish(job, False, {"message": message, "completed": (job.progress or (0,))[0]})
    return True


def _render_in_the_way(job):
    """A render runs that is not this job's own. It reads the scene on a thread of its own, so changing
    or drawing the scene meanwhile can crash Blender. That is also what a render does that its client
    gave up: Blender cannot stop it from outside, and it ends by itself."""
    return (
        job.method != "render" and bpy.app.is_job_running("RENDER") and (job.method in WRITES or job.method in DRAWING)
    )


def _read_must_wait(job):
    """True while a read that draws has to wait for a render. Gives up after a while and says why."""
    if job.method not in DRAWING or not _render_in_the_way(job):
        return False
    now = time.perf_counter()
    job.blocked = job.blocked or now
    if now - job.blocked > USER_PATIENCE:
        _reads.remove(job)
        _finish(job, False, {"message": "Blender is rendering; ask the user to wait for it or to press Esc"})
    return True


def _next_job():
    """Oldest request first, except that reads pass a write that has been running for long."""
    for queue in (_reads, _writes):
        while queue and queue[0].cancelled:
            _give_up(queue.popleft())
    runnable = [job for job in list(_reads) if not _read_must_wait(job)]
    if not _writes or _wait_for_user(_writes[0]):
        return runnable[0] if runnable else None
    write = _writes[0]
    if not runnable:
        return write
    read = runnable[0]
    if read.arrived < write.arrived or (write.started and time.perf_counter() - write.started > OVERTAKE):
        return read
    return write


def _mark_changed(job):
    global _unsaved_undo
    if job.method in UNDOABLE and not job.unchanged:
        label = f"{job.client.name}: {job.params.get('label') or job.method}"
        _unsaved_undo = (job.client.owner, label, time.perf_counter())


def save_undo():
    """Give pending changes their undo step now."""
    global _unsaved_undo
    if _unsaved_undo is None:
        return
    if bpy.app.is_job_running("RENDER"):
        return  # writing the undo step reads the screen that the render is using; it follows later
    (owner, label, _), _unsaved_undo = _unsaved_undo, None
    if bpy.context.preferences.edit.use_global_undo:
        with _in_window():
            if bpy.ops.ed.undo_push.poll():
                bpy.ops.ed.undo_push(message=label[:60])
                history.append((owner, label, users_last_action()))
                del history[: -max(1, bpy.context.preferences.edit.undo_steps)]  # Blender keeps no more
                undone.clear()


def users_last_action():
    """Changes whenever the user runs an operator in Blender."""
    operators = bpy.context.window_manager.operators
    return operators[-1].as_pointer() if len(operators) else 0


def data_replaced(file_loaded):
    """Undo, redo and opening a file put new data in place of everything."""
    global _unsaved_undo, epoch
    epoch += 1
    if file_loaded:
        _unsaved_undo = None
    if file_loaded or _current is None:  # the user pressed Ctrl+Z, so the list is out of step
        history.clear()
        undone.clear()


def _work(until):
    """Run queued requests until the time is used up or the queue is empty. Return True if any ran."""
    global _last_request, _idle
    worked = _idle = False
    while time.perf_counter() < until:
        _sort_inbox()
        job = _next_job()
        if job is None:
            _idle = bool(_writes)  # for the user
            break
        worked = True
        queue = _reads if job.method in READS else _writes
        done = _advance(job)
        while not done and not job.waiting and not job.cancelled and time.perf_counter() < until:
            done = _advance(job)
        if done:
            queue.remove(job)
            _mark_changed(job)
        elif job.progress and job.progress != job.reported:
            job.reported = job.progress
            job.client.send({"id": job.id, "progress": job.progress})
        if not done and job.waiting:
            _idle = True
            return False
    if worked:
        _last_request = time.perf_counter()
    return worked


def _tick():
    """One turn of the pump. Return the seconds until the next one."""
    global _last_tick, _tick_ended
    began = _last_tick = time.perf_counter()
    if not _clients and not _writes:
        save_undo()
        return EMPTY
    # As long as the last redraw took, so that a heavy scene slows work down by half at most.
    redraw = began - _tick_ended
    until = began + min(max(SLICE[0], redraw), SLICE[1])

    worked = _work(until)
    while worked and not _writes and _waker.wait(LINGER) and time.perf_counter() < until:
        worked = _work(until)

    now = time.perf_counter()
    if _unsaved_undo and not _writes and not unsettled and now - _unsaved_undo[2] > UNDO_DELAY:
        save_undo()
    busy = bool(_inbox or _reads or _writes) and not _idle
    if not busy and now - _last_request > ATTENTIVE:
        interval = REST
    else:
        interval = 0.0
        if not busy and not worked and not _animation_playing():
            _waker.wait(WAIT)
            _work(time.perf_counter() + SLICE[0])
        _waker.skip_sleep()
    _tick_ended = time.perf_counter()
    return interval


def _animation_playing():
    return any(window.screen.is_animation_playing for window in bpy.context.window_manager.windows)


def pump():
    """bpy.app.timers callback. It must survive everything, or the bridge would go silent."""
    global _failures
    if _current is not None:  # an operator runs its own event loop inside a job
        return REST
    try:
        return _tick()
    except Exception:
        _failures += 1
        if _failures <= 5:
            traceback.print_exc()
        return REST


def serve_in_background(running):
    """Replacement for the timer in `blender --background`, where timers do not run."""
    global _last_tick
    while running():
        _last_tick = time.perf_counter()
        _waker.wait(0.5)
        while _work(time.perf_counter() + 1.0) or _writes:
            if _idle:
                _waker.wait(WAIT)


def start():
    """Call on the main thread."""
    global _waker, _main_thread, _last_request, _tick_ended
    _main_thread = threading.get_ident()
    _last_request = _tick_ended = time.perf_counter()
    if _waker is None:
        _waker = waker.create()
    if not bpy.app.background and not bpy.app.timers.is_registered(pump):
        bpy.app.timers.register(pump, persistent=True)


def stop():
    """The waker stays: a socket thread may still be about to use it."""
    if bpy.app.timers.is_registered(pump):
        bpy.app.timers.unregister(pump)
    for queue in (_reads, _writes):
        for job in [job for job in queue if job is not _current]:
            queue.remove(job)
            _give_up(job)
