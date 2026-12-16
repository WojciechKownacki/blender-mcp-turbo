"""Let Blender's main thread sleep until there is something to do.

Blender's window loop (wm_window_events_process in wm_window.cc) sleeps up to 5 ms
whenever it finds no window event, and nothing can interrupt that sleep. A request
that arrives during it waits. So while a client is active, the timer callback does
the waiting itself, for at most as long as Blender would have slept, on a primitive
that wakes at once when a request arrives. On Windows the same wait also returns on
mouse, keyboard and paint messages, so the interface reacts sooner than before.

`skip_sleep` then leaves one empty thread message behind. Blender's event pump finds
it, counts it as an event and goes straight to the next iteration.
"""

import sys
import threading


class _EventWaker:
    """Portable version: waits on a Python event. Blender still adds its own sleep."""

    def __init__(self):
        self._event = threading.Event()

    def wake(self):
        self._event.set()

    def wait(self, seconds):
        """Return True when a request woke us, False on timeout."""
        woke = self._event.wait(seconds)
        self._event.clear()
        return woke

    def skip_sleep(self):
        pass

    def close(self):
        pass


class _WindowsWaker:
    QS_ALLINPUT = 0x04FF
    MWMO_INPUTAVAILABLE = 0x0004

    def __init__(self):
        import ctypes
        from ctypes import wintypes as w

        user32 = ctypes.WinDLL("user32")
        kernel32 = ctypes.WinDLL("kernel32")
        kernel32.CreateEventW.argtypes = (w.LPVOID, w.BOOL, w.BOOL, w.LPCWSTR)
        kernel32.CreateEventW.restype = w.HANDLE
        self._set = kernel32.SetEvent
        self._set.argtypes = (w.HANDLE,)
        self._close = kernel32.CloseHandle
        self._close.argtypes = (w.HANDLE,)
        self._wait = user32.MsgWaitForMultipleObjectsEx
        self._wait.argtypes = (w.DWORD, ctypes.POINTER(w.HANDLE), w.DWORD, w.DWORD, w.DWORD)
        self._wait.restype = w.DWORD
        self._post = user32.PostThreadMessageW
        self._post.argtypes = (w.DWORD, w.UINT, w.WPARAM, w.LPARAM)
        self._thread = kernel32.GetCurrentThreadId()  # created on the main thread
        self._event = kernel32.CreateEventW(None, False, False, None)
        if not self._event:
            raise OSError("CreateEventW failed")
        self._handles = (w.HANDLE * 1)(self._event)

    def wake(self):
        self._set(self._event)

    def wait(self, seconds):
        ms = max(0, round(seconds * 1000))
        return self._wait(1, self._handles, ms, self.QS_ALLINPUT, self.MWMO_INPUTAVAILABLE) == 0

    def skip_sleep(self):
        self._post(self._thread, 0, 0, 0)  # WM_NULL

    def close(self):
        self._close(self._event)


def create():
    """Call on Blender's main thread."""
    return _WindowsWaker() if sys.platform == "win32" else _EventWaker()
