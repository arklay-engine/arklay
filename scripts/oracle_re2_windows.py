"""The Win32 side of scripts/oracle-re2.py: a debugger for the 32-bit game, which
runs with its window out of sight, and its sound (process loopback), with ctypes alone.

`oracle-re2.py` imports this on Windows only. Python is 64-bit and the game 32-bit, so the
debugger reads and writes the game's registers through `Wow64GetThreadContext` and
`Wow64SetThreadContext`, and its breakpoints and single steps arrive as the WOW64 exception
codes. See "On Windows" in oracle/re2.md.
"""

from __future__ import annotations

import ctypes
import ctypes.wintypes as wt
import os
import time
from pathlib import Path
from typing import Callable

kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
user32 = ctypes.WinDLL("user32", use_last_error=True)

DEBUG_ONLY_THIS_PROCESS = 0x00000002
CREATE_UNICODE_ENVIRONMENT = 0x00000400
STARTF_USESHOWWINDOW = 0x00000001
STARTF_USEPOSITION = 0x00000004
SW_HIDE = 0
OFF_SCREEN = -32000
GWL_EXSTYLE = -20
WS_EX_TOOLWINDOW, WS_EX_APPWINDOW = 0x00000080, 0x00040000
ERROR_SEM_TIMEOUT = 121

EXCEPTION_DEBUG_EVENT = 1
CREATE_THREAD_DEBUG_EVENT = 2
CREATE_PROCESS_DEBUG_EVENT = 3
EXIT_THREAD_DEBUG_EVENT = 4
EXIT_PROCESS_DEBUG_EVENT = 5
LOAD_DLL_DEBUG_EVENT = 6

DBG_CONTINUE = 0x00010002
DBG_EXCEPTION_NOT_HANDLED = 0x80010001

# A 32-bit thread's `int3` and trap flag arrive with the WOW64 codes; the 64-bit
# loader's own breakpoint with the native one.
BREAKPOINTS = (0x80000003, 0x4000001F)
SINGLE_STEPS = (0x80000004, 0x4000001E)
TRAP_FLAG = 0x100

WOW64_CONTEXT_CONTROL = 0x00010001
WOW64_CONTEXT_INTEGER = 0x00010002
WOW64_CONTEXT_ALL = 0x0001003F

MEM_COMMIT, MEM_COMMIT_RESERVE = 0x1000, 0x3000
PAGE_READWRITE = 0x04
PAGE_EXECUTE_READWRITE = 0x40


class GameExited(Exception):
    pass


class EXCEPTION_RECORD(ctypes.Structure):
    _fields_ = [
        ("ExceptionCode", wt.DWORD),
        ("ExceptionFlags", wt.DWORD),
        ("ExceptionRecord", ctypes.c_void_p),
        ("ExceptionAddress", ctypes.c_void_p),
        ("NumberParameters", wt.DWORD),
        ("ExceptionInformation", ctypes.c_size_t * 15),
    ]


class EXCEPTION_DEBUG_INFO(ctypes.Structure):
    _fields_ = [("ExceptionRecord", EXCEPTION_RECORD), ("dwFirstChance", wt.DWORD)]


class CREATE_THREAD_DEBUG_INFO(ctypes.Structure):
    _fields_ = [("hThread", wt.HANDLE), ("lpThreadLocalBase", ctypes.c_void_p), ("lpStartAddress", ctypes.c_void_p)]


class CREATE_PROCESS_DEBUG_INFO(ctypes.Structure):
    _fields_ = [
        ("hFile", wt.HANDLE),
        ("hProcess", wt.HANDLE),
        ("hThread", wt.HANDLE),
        ("lpBaseOfImage", ctypes.c_void_p),
        ("dwDebugInfoFileOffset", wt.DWORD),
        ("nDebugInfoSize", wt.DWORD),
        ("lpThreadLocalBase", ctypes.c_void_p),
        ("lpStartAddress", ctypes.c_void_p),
        ("lpImageName", ctypes.c_void_p),
        ("fUnicode", wt.WORD),
    ]


class LOAD_DLL_DEBUG_INFO(ctypes.Structure):
    _fields_ = [
        ("hFile", wt.HANDLE),
        ("lpBaseOfDll", ctypes.c_void_p),
        ("dwDebugInfoFileOffset", wt.DWORD),
        ("nDebugInfoSize", wt.DWORD),
        ("lpImageName", ctypes.c_void_p),
        ("fUnicode", wt.WORD),
    ]


class DEBUG_EVENT_INFO(ctypes.Union):
    _fields_ = [
        ("Exception", EXCEPTION_DEBUG_INFO),
        ("CreateThread", CREATE_THREAD_DEBUG_INFO),
        ("CreateProcessInfo", CREATE_PROCESS_DEBUG_INFO),
        ("LoadDll", LOAD_DLL_DEBUG_INFO),
        ("ExitCode", wt.DWORD),
        ("raw", ctypes.c_byte * 176),
    ]


class DEBUG_EVENT(ctypes.Structure):
    _fields_ = [
        ("dwDebugEventCode", wt.DWORD),
        ("dwProcessId", wt.DWORD),
        ("dwThreadId", wt.DWORD),
        ("u", DEBUG_EVENT_INFO),
    ]


class WOW64_FLOATING_SAVE_AREA(ctypes.Structure):
    _fields_ = [(name, wt.DWORD) for name in (
        "ControlWord", "StatusWord", "TagWord", "ErrorOffset", "ErrorSelector", "DataOffset", "DataSelector",
    )] + [("RegisterArea", ctypes.c_byte * 80), ("Cr0NpxState", wt.DWORD)]


class WOW64_CONTEXT(ctypes.Structure):
    """A 32-bit thread's registers. `rax`, `rip` and `rsp` are the names the Linux backend's `Regs` uses."""

    _fields_ = (
        [(name, wt.DWORD) for name in ("ContextFlags", "Dr0", "Dr1", "Dr2", "Dr3", "Dr6", "Dr7")]
        + [("FloatSave", WOW64_FLOATING_SAVE_AREA)]
        + [(name, wt.DWORD) for name in (
            "SegGs", "SegFs", "SegEs", "SegDs", "Edi", "Esi", "Ebx", "Edx", "Ecx", "Eax", "Ebp", "Eip",
            "SegCs", "EFlags", "Esp", "SegSs",
        )]
        + [("ExtendedRegisters", ctypes.c_byte * 512)]
    )

    @property
    def rax(self) -> int:
        return self.Eax

    @rax.setter
    def rax(self, value: int) -> None:
        self.Eax = value & 0xFFFFFFFF

    @property
    def rip(self) -> int:
        return self.Eip

    @rip.setter
    def rip(self, value: int) -> None:
        self.Eip = value & 0xFFFFFFFF

    @property
    def rsp(self) -> int:
        return self.Esp


assert ctypes.sizeof(WOW64_CONTEXT) == 716


class STARTUPINFOW(ctypes.Structure):
    _fields_ = [
        ("cb", wt.DWORD), ("lpReserved", wt.LPWSTR), ("lpDesktop", wt.LPWSTR), ("lpTitle", wt.LPWSTR),
        ("dwX", wt.DWORD), ("dwY", wt.DWORD), ("dwXSize", wt.DWORD), ("dwYSize", wt.DWORD),
        ("dwXCountChars", wt.DWORD), ("dwYCountChars", wt.DWORD), ("dwFillAttribute", wt.DWORD),
        ("dwFlags", wt.DWORD), ("wShowWindow", wt.WORD), ("cbReserved2", wt.WORD),
        ("lpReserved2", ctypes.c_void_p), ("hStdInput", wt.HANDLE), ("hStdOutput", wt.HANDLE),
        ("hStdError", wt.HANDLE),
    ]


class PROCESS_INFORMATION(ctypes.Structure):
    _fields_ = [("hProcess", wt.HANDLE), ("hThread", wt.HANDLE), ("dwProcessId", wt.DWORD), ("dwThreadId", wt.DWORD)]


def _api(dll, name, restype, *argtypes):
    function = getattr(dll, name)
    function.restype = restype
    function.argtypes = argtypes
    return function


CreateProcessW = _api(
    kernel32, "CreateProcessW", wt.BOOL, wt.LPCWSTR, wt.LPWSTR, ctypes.c_void_p, ctypes.c_void_p, wt.BOOL,
    wt.DWORD, ctypes.c_void_p, wt.LPCWSTR, ctypes.POINTER(STARTUPINFOW), ctypes.POINTER(PROCESS_INFORMATION),
)
WaitForDebugEvent = _api(kernel32, "WaitForDebugEvent", wt.BOOL, ctypes.POINTER(DEBUG_EVENT), wt.DWORD)
ContinueDebugEvent = _api(kernel32, "ContinueDebugEvent", wt.BOOL, wt.DWORD, wt.DWORD, wt.DWORD)
DebugSetProcessKillOnExit = _api(kernel32, "DebugSetProcessKillOnExit", wt.BOOL, wt.BOOL)
ReadProcessMemory = _api(
    kernel32, "ReadProcessMemory", wt.BOOL, wt.HANDLE, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t,
    ctypes.POINTER(ctypes.c_size_t),
)
WriteProcessMemory = _api(
    kernel32, "WriteProcessMemory", wt.BOOL, wt.HANDLE, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t,
    ctypes.POINTER(ctypes.c_size_t),
)
FlushInstructionCache = _api(kernel32, "FlushInstructionCache", wt.BOOL, wt.HANDLE, ctypes.c_void_p, ctypes.c_size_t)
Wow64GetThreadContext = _api(kernel32, "Wow64GetThreadContext", wt.BOOL, wt.HANDLE, ctypes.POINTER(WOW64_CONTEXT))
Wow64SetThreadContext = _api(kernel32, "Wow64SetThreadContext", wt.BOOL, wt.HANDLE, ctypes.POINTER(WOW64_CONTEXT))
Wow64SuspendThread = _api(kernel32, "Wow64SuspendThread", wt.DWORD, wt.HANDLE)
ResumeThread = _api(kernel32, "ResumeThread", wt.DWORD, wt.HANDLE)
TerminateProcess = _api(kernel32, "TerminateProcess", wt.BOOL, wt.HANDLE, wt.UINT)
GetFinalPathNameByHandleW = _api(kernel32, "GetFinalPathNameByHandleW", wt.DWORD, wt.HANDLE, wt.LPWSTR, wt.DWORD, wt.DWORD)
CloseHandle = _api(kernel32, "CloseHandle", wt.BOOL, wt.HANDLE)
VirtualAllocEx = _api(
    kernel32, "VirtualAllocEx", ctypes.c_void_p, wt.HANDLE, ctypes.c_void_p, ctypes.c_size_t, wt.DWORD, wt.DWORD
)


class MEMORY_BASIC_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("BaseAddress", ctypes.c_void_p), ("AllocationBase", ctypes.c_void_p), ("AllocationProtect", wt.DWORD),
        ("PartitionId", wt.WORD), ("RegionSize", ctypes.c_size_t), ("State", wt.DWORD), ("Protect", wt.DWORD),
        ("Type", wt.DWORD),
    ]


VirtualQueryEx = _api(
    kernel32, "VirtualQueryEx", ctypes.c_size_t, wt.HANDLE, ctypes.c_void_p, ctypes.POINTER(MEMORY_BASIC_INFORMATION),
    ctypes.c_size_t,
)


def _fail(what: str) -> OSError:
    error = ctypes.get_last_error()
    return OSError(error, f"{what}: {ctypes.FormatError(error).strip()}")


class Debuggee:
    """The game, started under the debugger. It runs only between `next_exception` calls."""

    def __init__(self, exe: Path, cwd: Path) -> None:
        startup = STARTUPINFOW()
        startup.cb = ctypes.sizeof(startup)
        # The window opens hidden and past the edge of every display, so that it is not in the way of whoever is at
        # the machine. (Classic REbirth shows it later, where it is; on a desktop of its own the game draws no
        # backgrounds.) Its picture doesn't need it seen: `DebugGame.back_buffer`.
        startup.dwFlags = STARTF_USESHOWWINDOW | STARTF_USEPOSITION
        startup.wShowWindow = SW_HIDE
        startup.dwX = startup.dwY = OFF_SCREEN & 0xFFFFFFFF
        info = PROCESS_INFORMATION()
        command = ctypes.create_unicode_buffer(f'"{exe}"')
        # The game isn't DPI-aware: run as if it were, so that on a scaled display Windows
        # leaves its window at 640x480, one pixel per pixel.
        variables = dict(os.environ, __COMPAT_LAYER="HighDpiAware")
        block = ctypes.create_unicode_buffer("".join(f"{k}={v}\0" for k, v in sorted(variables.items())) + "\0")
        if not CreateProcessW(
            str(exe), command, None, None, False, DEBUG_ONLY_THIS_PROCESS | CREATE_UNICODE_ENVIRONMENT,
            block, str(cwd), ctypes.byref(startup), ctypes.byref(info),
        ):
            raise _fail(f"CreateProcessW({exe})")
        # Our exit, however it comes, ends the game too.
        DebugSetProcessKillOnExit(True)
        self.process = info.hProcess
        self.pid = info.dwProcessId
        CloseHandle(info.hThread)
        self.threads: dict[int, int] = {}  # Thread id to the handle its debug event gave.
        self.pending: list[int] | None = None  # The event to continue: process, thread, status.
        self.exited = False
        # Called with the base and the file of each DLL as it is mapped, before any of its code runs. When it returns
        # true, `next_exception` returns None there and then, with the game still stopped at the load.
        self.on_dll: Callable[[int, Path], object] | None = None

    def next_exception(self, timeout: float | None = None) -> tuple[int, int, int] | None:
        """Let the game run until a thread raises an exception, as (thread, code, address).

        The whole game stays stopped until the next call; `pass_exception` hands the exception
        to the game's own handlers instead of carrying on. None if `timeout` seconds pass first, or
        where `on_dll` asks to stop."""
        deadline = None if timeout is None else time.monotonic() + timeout
        event = DEBUG_EVENT()
        while True:
            self._continue()
            if self.exited:
                raise GameExited()
            # In short waits, so that Ctrl+C gets through.
            wait = 0.2 if deadline is None else max(0.0, min(0.2, deadline - time.monotonic()))
            if not WaitForDebugEvent(ctypes.byref(event), int(wait * 1000)):
                if ctypes.get_last_error() != ERROR_SEM_TIMEOUT:
                    raise _fail("WaitForDebugEvent")
                if deadline is not None and time.monotonic() >= deadline:
                    return None
                continue
            self.pending = [event.dwProcessId, event.dwThreadId, DBG_CONTINUE]
            code = event.dwDebugEventCode
            if code == EXCEPTION_DEBUG_EVENT:
                record = event.u.Exception.ExceptionRecord
                return event.dwThreadId, record.ExceptionCode, record.ExceptionAddress or 0
            if code == CREATE_PROCESS_DEBUG_EVENT:
                info = event.u.CreateProcessInfo
                if info.hFile:
                    CloseHandle(info.hFile)
                self.threads[event.dwThreadId] = info.hThread
            elif code == CREATE_THREAD_DEBUG_EVENT:
                self.threads[event.dwThreadId] = event.u.CreateThread.hThread
            elif code == EXIT_THREAD_DEBUG_EVENT:
                self.threads.pop(event.dwThreadId, None)
            elif code == LOAD_DLL_DEBUG_EVENT:
                info = event.u.LoadDll
                if info.hFile:
                    path = ctypes.create_unicode_buffer(1024)
                    named = self.on_dll and GetFinalPathNameByHandleW(info.hFile, path, len(path), 0)
                    CloseHandle(info.hFile)
                    if named and self.on_dll(info.lpBaseOfDll, Path(path.value.removeprefix("\\\\?\\"))):
                        return None
            elif code == EXIT_PROCESS_DEBUG_EVENT:
                self.exited = True

    def pass_exception(self) -> None:
        """Give the exception just reported to the game's own handlers."""
        if self.pending:
            self.pending[2] = DBG_EXCEPTION_NOT_HANDLED

    def release(self) -> None:
        """Continue the event just reported without waiting for the next."""
        self._continue()

    def _continue(self) -> None:
        if self.pending:
            process, thread, status = self.pending
            self.pending = None
            if not ContinueDebugEvent(process, thread, status):
                raise _fail("ContinueDebugEvent")

    def read(self, address: int, size: int) -> bytes:
        buffer = ctypes.create_string_buffer(size)
        done = ctypes.c_size_t()
        if not ReadProcessMemory(self.process, address, buffer, size, ctypes.byref(done)) or done.value != size:
            raise _fail(f"ReadProcessMemory({address:#x}, {size})")
        return buffer.raw

    def write(self, address: int, data: bytes) -> None:
        done = ctypes.c_size_t()
        if not WriteProcessMemory(self.process, address, data, len(data), ctypes.byref(done)) or done.value != len(data):
            raise _fail(f"WriteProcessMemory({address:#x}, {len(data)})")
        FlushInstructionCache(self.process, address, len(data))

    def get_context(self, tid: int) -> WOW64_CONTEXT:
        context = WOW64_CONTEXT()
        context.ContextFlags = WOW64_CONTEXT_CONTROL | WOW64_CONTEXT_INTEGER
        if not Wow64GetThreadContext(self.threads[tid], ctypes.byref(context)):
            raise _fail("Wow64GetThreadContext")
        return context

    def set_context(self, tid: int, context: WOW64_CONTEXT) -> None:
        if not Wow64SetThreadContext(self.threads[tid], ctypes.byref(context)):
            raise _fail("Wow64SetThreadContext")

    def get_all(self, tid: int) -> WOW64_CONTEXT:
        """Every register, the floating point ones included."""
        context = WOW64_CONTEXT()
        context.ContextFlags = WOW64_CONTEXT_ALL
        if not Wow64GetThreadContext(self.threads[tid], ctypes.byref(context)):
            raise _fail("Wow64GetThreadContext")
        return context

    def allocate(self, size: int) -> int:
        """Memory in the game for code and data of ours."""
        address = VirtualAllocEx(self.process, None, size, MEM_COMMIT_RESERVE, PAGE_EXECUTE_READWRITE)
        if not address:
            raise _fail("VirtualAllocEx")
        return address

    def stack_bottom(self, pointer: int) -> int:
        """The lowest address in use of the stack `pointer` is in: above its guard page and what is only reserved."""
        info = MEMORY_BASIC_INFORMATION()

        def query(address: int) -> None:
            if not VirtualQueryEx(self.process, address, ctypes.byref(info), ctypes.sizeof(info)):
                raise _fail(f"VirtualQueryEx({address:#x})")

        query(pointer)
        address = info.AllocationBase or pointer  # None in free memory.
        while address < pointer:
            query(address)
            if info.State == MEM_COMMIT and info.Protect == PAGE_READWRITE:
                return address
            address += info.RegionSize
        raise OSError(f"no stack at {pointer:#x}")

    def suspend(self, tid: int) -> None:
        if Wow64SuspendThread(self.threads[tid]) == 0xFFFFFFFF:
            raise _fail("SuspendThread")

    def resume(self, tid: int) -> None:
        if ResumeThread(self.threads[tid]) == 0xFFFFFFFF:
            raise _fail("ResumeThread")

    def terminate(self) -> None:
        """End the game and wait for it to go."""
        if not self.exited:
            TerminateProcess(self.process, 1)
            deadline = time.monotonic() + 10
            try:
                while not self.exited and time.monotonic() < deadline:
                    self.next_exception(0.5)
            except GameExited:
                pass
            self._continue()
        CloseHandle(self.process)


# ---------------------------------------------------------------- the window

WNDENUMPROC = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
EnumWindows = _api(user32, "EnumWindows", wt.BOOL, WNDENUMPROC, wt.LPARAM)
GetWindowThreadProcessId = _api(user32, "GetWindowThreadProcessId", wt.DWORD, wt.HWND, ctypes.POINTER(wt.DWORD))
GetWindowLongW = _api(user32, "GetWindowLongW", ctypes.c_long, wt.HWND, ctypes.c_int)
SetWindowLongW = _api(user32, "SetWindowLongW", ctypes.c_long, wt.HWND, ctypes.c_int, ctypes.c_long)


def leave_taskbar(pid: int) -> None:
    """Make the process's windows tool windows, which have no button on the taskbar.

    From a thread of its own: the call waits for the window's thread, which the debugger may be holding."""
    import threading

    def visit(hwnd, _):
        owner = wt.DWORD()
        GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid:
            style = GetWindowLongW(hwnd, GWL_EXSTYLE)
            SetWindowLongW(hwnd, GWL_EXSTYLE, style & ~WS_EX_APPWINDOW | WS_EX_TOOLWINDOW)
        return True

    threading.Thread(target=lambda: EnumWindows(WNDENUMPROC(visit), 0), daemon=True).start()


# ---------------------------------------------------------------- COM, by hand

E_NOINTERFACE = 0x80004002 - (1 << 32)


class GUID(ctypes.Structure):
    _fields_ = [("Data1", wt.DWORD), ("Data2", wt.WORD), ("Data3", wt.WORD), ("Data4", ctypes.c_ubyte * 8)]

    @classmethod
    def parse(cls, text: str) -> "GUID":
        import uuid

        return cls.from_buffer_copy(uuid.UUID(text).bytes_le)


def _method(interface, index: int, *argtypes, restype=ctypes.HRESULT):
    """The `index`th method of a COM interface pointer's vtable, bound to it."""
    vtable = ctypes.cast(interface, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents
    function = ctypes.WINFUNCTYPE(restype, ctypes.c_void_p, *argtypes)(vtable[index])
    return lambda *args: function(interface, *args)


def _query(interface, iid: "GUID") -> ctypes.c_void_p:
    out = ctypes.c_void_p()
    _method(interface, 0, ctypes.POINTER(GUID), ctypes.POINTER(ctypes.c_void_p))(ctypes.byref(iid), ctypes.byref(out))
    return out


def _release(interface) -> None:
    if interface:
        _method(interface, 2, restype=wt.ULONG)()


ES_CONTINUOUS = 0x80000000
ES_SYSTEM_REQUIRED = 0x00000001
SetThreadExecutionState = _api(kernel32, "SetThreadExecutionState", wt.DWORD, wt.DWORD)


def keep_awake() -> None:
    """Keep the machine from sleeping until `let_sleep`."""
    SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)


def let_sleep() -> None:
    SetThreadExecutionState(ES_CONTINUOUS)


# ---------------------------------------------------------------- the sound
#
# The game's own audio, and nothing else's, through process loopback capture: the audio
# engine's `VAD\Process_Loopback` device, activated for the game's process tree (Windows 10
# 2004 and later). It is the counterpart of the private PulseAudio sink the Wine path uses.

ole32 = ctypes.OleDLL("ole32")
mmdevapi = ctypes.OleDLL("mmdevapi")

VT_BLOB = 65
AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK = 1
PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE = 0
AUDCLNT_SHAREMODE_SHARED = 0
AUDCLNT_STREAMFLAGS_LOOPBACK = 0x00020000
AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM = 0x80000000
AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY = 0x08000000
AUDCLNT_BUFFERFLAGS_SILENT = 0x2
COINIT_MULTITHREADED = 0x0
IID_IUnknown = GUID.parse("00000000-0000-0000-C000-000000000046")
IID_IAgileObject = GUID.parse("94ea2b94-e9cc-49e0-c0ff-ee64ca8f5b90")
IID_IActivateAudioInterfaceCompletionHandler = GUID.parse("41D949AB-9862-444A-80F6-C261334DA5EB")
IID_IAudioClient = GUID.parse("1CB9AD4C-DBFA-4c32-B178-C2F568A703B2")
IID_IAudioCaptureClient = GUID.parse("C8ADBD64-E71E-48a0-A4DE-185C395CD317")


class WAVEFORMATEX(ctypes.Structure):
    _fields_ = [
        ("wFormatTag", wt.WORD), ("nChannels", wt.WORD), ("nSamplesPerSec", wt.DWORD),
        ("nAvgBytesPerSec", wt.DWORD), ("nBlockAlign", wt.WORD), ("wBitsPerSample", wt.WORD), ("cbSize", wt.WORD),
    ]


class PROCESS_LOOPBACK_PARAMS(ctypes.Structure):
    _fields_ = [("ActivationType", ctypes.c_int), ("TargetProcessId", wt.DWORD), ("ProcessLoopbackMode", ctypes.c_int)]


class BLOB(ctypes.Structure):
    _fields_ = [("cbSize", wt.ULONG), ("pBlobData", ctypes.c_void_p)]


class PROPVARIANT(ctypes.Structure):
    _fields_ = [("vt", wt.WORD), ("reserved", wt.WORD * 3), ("blob", BLOB)]


class _CompletionHandler:
    """A static `IActivateAudioInterfaceCompletionHandler` that is also agile, so the audio
    engine may call it from any thread. Python owns it, so it doesn't count references."""

    def __init__(self) -> None:
        import threading

        self.done = threading.Event()
        qi = ctypes.WINFUNCTYPE(ctypes.HRESULT, ctypes.c_void_p, ctypes.POINTER(GUID), ctypes.POINTER(ctypes.c_void_p))
        ref = ctypes.WINFUNCTYPE(wt.ULONG, ctypes.c_void_p)
        completed = ctypes.WINFUNCTYPE(ctypes.HRESULT, ctypes.c_void_p, ctypes.c_void_p)
        known = [bytes(iid) for iid in (IID_IUnknown, IID_IAgileObject, IID_IActivateAudioInterfaceCompletionHandler)]

        def query(this, iid, out):
            if bytes(iid.contents) in known:
                out[0] = this
                return 0
            out[0] = None
            return E_NOINTERFACE

        def activate_completed(this, operation):
            self.done.set()
            return 0

        self.functions = [qi(query), ref(lambda this: 1), ref(lambda this: 1), completed(activate_completed)]
        self.vtable = (ctypes.c_void_p * 4)(*[ctypes.cast(f, ctypes.c_void_p) for f in self.functions])
        self.object = ctypes.c_void_p(ctypes.addressof(self.vtable))
        self.pointer = ctypes.addressof(self.object)


CLSID_MMDeviceEnumerator = GUID.parse("BCDE0395-E52F-467C-8E3D-C4579291692E")
IID_IMMDeviceEnumerator = GUID.parse("A95664D2-9614-4F35-A746-DE8DB63617E6")
IID_IAudioSessionManager2 = GUID.parse("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F")
IID_IAudioSessionControl2 = GUID.parse("BFB7FF88-7239-4FC9-8FA2-07C950BE9C6D")
IID_ISimpleAudioVolume = GUID.parse("87CE5498-68D6-44E5-9215-6DA47EF883D8")
CLSCTX_ALL = 23
WAVE_FORMAT_IEEE_FLOAT = 3
QUIET = 1 / 4096  # The game's volume while it is recorded, 72 dB down: a power of two, so floats lose nothing.


def quieten(pid: int) -> float | None:
    """Set the volume the default output plays the process's sound at to `QUIET`, and return what it was (the
    loudest, of several); None while it has no sound there."""
    pointer = ctypes.POINTER(ctypes.c_void_p)
    held = []

    def got(interface):
        held.append(interface)
        return interface

    try:
        devices = got(ctypes.c_void_p())
        ole32.CoCreateInstance(ctypes.byref(CLSID_MMDeviceEnumerator), None, CLSCTX_ALL,
                               ctypes.byref(IID_IMMDeviceEnumerator), ctypes.byref(devices))
        device = got(ctypes.c_void_p())
        _method(devices, 4, ctypes.c_int, ctypes.c_int, pointer)(0, 0, ctypes.byref(device))
        manager = got(ctypes.c_void_p())
        _method(device, 3, ctypes.POINTER(GUID), wt.DWORD, ctypes.c_void_p, pointer)(
            ctypes.byref(IID_IAudioSessionManager2), CLSCTX_ALL, None, ctypes.byref(manager)
        )
        sessions = got(ctypes.c_void_p())
        _method(manager, 5, pointer)(ctypes.byref(sessions))
        count = ctypes.c_int()
        _method(sessions, 3, ctypes.POINTER(ctypes.c_int))(ctypes.byref(count))
        found = None
        for index in range(count.value):
            session = got(ctypes.c_void_p())
            _method(sessions, 4, ctypes.c_int, pointer)(index, ctypes.byref(session))
            control = got(_query(session, IID_IAudioSessionControl2))
            owner = wt.DWORD()
            _method(control, 14, ctypes.POINTER(wt.DWORD))(ctypes.byref(owner))
            if owner.value == pid:
                volume = got(_query(control, IID_ISimpleAudioVolume))
                was = ctypes.c_float()
                _method(volume, 4, ctypes.POINTER(ctypes.c_float))(ctypes.byref(was))
                _method(volume, 3, ctypes.c_float, ctypes.c_void_p)(QUIET, None)
                found = max(found or 0.0, was.value)
        return found
    finally:
        for interface in reversed(held):
            _release(interface)


def restored(data: bytes, volume: float) -> bytes:
    """32-bit float samples played at `volume`, as 16-bit ones at the game's own."""
    import array

    samples = array.array("f", data)
    scale = 32768 / volume
    return array.array("h", [max(-32768, min(32767, round(sample * scale))) for sample in samples]).tobytes()


class SoundRecorder:
    """Write what process `pid` (and its children) plays to a 16-bit stereo 44.1 kHz WAV, and keep it off the speakers.

    The loopback hands over the sound at the volume it is played at, after the process's own volume, so that is
    turned down (`quieten`) and the samples back up (`restored`).

    The loopback stream has nothing while the game is silent, so each packet is placed by its
    timestamp, with silence filling the gaps: the file's time is wall-clock time from
    `started` (a `time.monotonic()` value), as the `.ticks` log needs."""

    RATE = 44100

    def __init__(self, pid: int, path: str) -> None:
        import threading
        import wave

        self.wav = wave.open(path, "wb")
        self.wav.setnchannels(2)
        self.wav.setsampwidth(2)
        self.wav.setframerate(self.RATE)
        self.pid = pid
        self.written = 0  # Frames written.
        self.quiet_from: float | None = None  # When (`time.perf_counter`) the game's volume became `QUIET`,
        self.before = 1.0  # and what it was until then.
        self.origin = time.perf_counter()
        self.started = time.monotonic()
        self.error: BaseException | None = None
        self.running = True
        ready = threading.Event()
        self.thread = threading.Thread(target=self._run, args=(ready,), daemon=True)
        self.thread.start()
        if not ready.wait(10):
            self.close()
            raise RuntimeError("process loopback capture did not start")
        if self.error:
            self.close()
            raise RuntimeError(f"process loopback capture failed: {self.error}")

    def _activate(self) -> ctypes.c_void_p:
        params = PROCESS_LOOPBACK_PARAMS(
            AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, self.pid, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
        )
        variant = PROPVARIANT()
        variant.vt = VT_BLOB
        variant.blob.cbSize = ctypes.sizeof(params)
        variant.blob.pBlobData = ctypes.addressof(params)
        handler = _CompletionHandler()
        operation = ctypes.c_void_p()
        mmdevapi.ActivateAudioInterfaceAsync(
            ctypes.c_wchar_p("VAD\\Process_Loopback"), ctypes.byref(IID_IAudioClient), ctypes.byref(variant),
            ctypes.c_void_p(handler.pointer), ctypes.byref(operation),
        )
        try:
            if not handler.done.wait(10):
                raise RuntimeError("the audio engine did not answer")
            result = ctypes.c_long()
            client = ctypes.c_void_p()
            _method(operation, 3, ctypes.POINTER(ctypes.c_long), ctypes.POINTER(ctypes.c_void_p))(
                ctypes.byref(result), ctypes.byref(client)
            )
            if result.value < 0:
                raise OSError(result.value, "activating the process loopback device")
            return client
        finally:
            _release(operation)

    def _look(self) -> bool:
        """Keep the game's volume down; whether it has any sound yet."""
        asked = time.perf_counter()
        try:
            was = quieten(self.pid)
        except OSError:  # No default output just now, or it is changing: the capture doesn't need one.
            return self.quiet_from is not None
        if was is None:
            return False
        if self.quiet_from is None:
            # Windows remembers an executable's volume, so it may have been down from the start.
            self.quiet_from, self.before = (0.0, QUIET) if was == QUIET else (asked, max(was, QUIET))
        elif was != QUIET:
            raise RuntimeError(f"the game's volume became {was:.4f} while it was recorded (another output device, or "
                               "something set it)")
        return True

    def _volume(self, when: float, data: bytes) -> float:
        """The volume a packet of `when` was played at."""
        if self.quiet_from is None or when < self.quiet_from:
            return self.before
        if when < self.quiet_from + 0.1:
            # The change isn't at once: what is louder than `QUIET` lets anything be was before it.
            import array

            samples = array.array("f", data)
            return QUIET if max(max(samples), -min(samples)) <= 1.5 * QUIET else self.before
        return QUIET

    def _run(self, ready) -> None:
        client = capture = ctypes.c_void_p()
        try:
            ole32.CoInitializeEx(None, COINIT_MULTITHREADED)
            client = self._activate()
            form = WAVEFORMATEX(WAVE_FORMAT_IEEE_FLOAT, 2, self.RATE, self.RATE * 8, 8, 32, 0)
            _method(client, 3, ctypes.c_int, wt.DWORD, ctypes.c_longlong, ctypes.c_longlong,
                    ctypes.POINTER(WAVEFORMATEX), ctypes.c_void_p)(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                2_000_000, 0, ctypes.byref(form), None,
            )
            capture = ctypes.c_void_p()
            _method(client, 14, ctypes.POINTER(GUID), ctypes.POINTER(ctypes.c_void_p))(
                ctypes.byref(IID_IAudioCaptureClient), ctypes.byref(capture)
            )
            get_buffer = _method(
                capture, 3, ctypes.POINTER(ctypes.c_void_p), ctypes.POINTER(ctypes.c_uint32),
                ctypes.POINTER(wt.DWORD), ctypes.POINTER(ctypes.c_uint64), ctypes.POINTER(ctypes.c_uint64),
            )
            release_buffer = _method(capture, 4, ctypes.c_uint32)
            next_packet = _method(capture, 5, ctypes.POINTER(ctypes.c_uint32))
            _method(client, 10)()
            ready.set()
            size = ctypes.c_uint32()
            data = ctypes.c_void_p()
            frames = ctypes.c_uint32()
            flags = wt.DWORD()
            position = ctypes.c_uint64()
            when = ctypes.c_uint64()
            look = 0.0  # When to look for the game's sound next: soon until it has some, for its first note.
            while self.running:
                next_packet(ctypes.byref(size))
                # (Before the first packet is taken, too: it needs the volume it was played at.)
                if time.monotonic() >= look or (size.value and self.quiet_from is None):
                    look = time.monotonic() + (1.0 if self._look() else 0.02)
                while size.value:
                    get_buffer(ctypes.byref(data), ctypes.byref(frames), ctypes.byref(flags),
                               ctypes.byref(position), ctypes.byref(when))
                    count = frames.value
                    if flags.value & AUDCLNT_BUFFERFLAGS_SILENT or not data or not count:
                        chunk = bytes(count * 4)
                    else:
                        samples = ctypes.string_at(data, count * 8)
                        chunk = restored(samples, self._volume(when.value / 1e7, samples))
                    release_buffer(count)
                    # `when` is in 100 ns units of the performance counter, which
                    # `time.perf_counter` reads.
                    at = round((when.value / 1e7 - self.origin) * self.RATE)
                    if at > self.written:
                        self.wav.writeframesraw(bytes((at - self.written) * 4))
                        self.written = at
                    self.wav.writeframesraw(chunk)
                    self.written += count
                    next_packet(ctypes.byref(size))
                time.sleep(0.005)
            _method(client, 11)()
        except BaseException as error:  # handed to the main thread
            self.error = error
            ready.set()
        finally:
            _release(capture)
            _release(client)

    def close(self) -> None:
        self.running = False
        self.thread.join(5)
        if self.thread.is_alive() and self.error is None:
            self.error = RuntimeError("the capture doesn't answer")
        # Silence to the end, so the file covers the whole run.
        end = round((time.perf_counter() - self.origin) * self.RATE)
        if end > self.written:
            self.wav.writeframesraw(bytes((end - self.written) * 4))
        self.wav.close()
