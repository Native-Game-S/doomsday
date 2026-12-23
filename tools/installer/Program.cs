using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Net.Cache;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using System.Threading;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Interop;
using System.Windows.Media;
using Microsoft.Win32;
using WinForms = System.Windows.Forms;

namespace GTA6Launcher {
    internal static class NativeWin32 {
        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        public static extern bool EnumDisplaySettingsW(IntPtr dev, int mode, [In, Out] byte[] dm);

        [DllImport("user32.dll")]
        public static extern bool SetProcessDpiAwarenessContext(IntPtr value);

        public static readonly IntPtr DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = new IntPtr(-4);

        [StructLayout(LayoutKind.Sequential)]
        public struct IO_COUNTERS {
            public ulong ReadOperationCount;
            public ulong WriteOperationCount;
            public ulong OtherOperationCount;
            public ulong ReadTransferCount;
            public ulong WriteTransferCount;
            public ulong OtherTransferCount;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct JOBOBJECT_BASIC_ACCOUNTING_INFORMATION {
            public long TotalUserTime;
            public long TotalKernelTime;
            public long ThisPeriodTotalUserTime;
            public long ThisPeriodTotalKernelTime;
            public uint TotalPageFaultCount;
            public uint TotalProcesses;
            public uint ActiveProcesses;
            public uint TotalTerminatedProcesses;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION {
            public JOBOBJECT_BASIC_ACCOUNTING_INFORMATION BasicInfo;
            public IO_COUNTERS IoInfo;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct STORAGE_PROPERTY_QUERY {
            public uint PropertyId;
            public uint QueryType;
            public byte AdditionalParameters;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct DEVICE_SEEK_PENALTY_DESCRIPTOR {
            public uint Version;
            public uint Size;
            [MarshalAs(UnmanagedType.U1)]
            public bool IncursSeekPenalty;
        }

        public const uint FILE_SHARE_READ = 1;
        public const uint FILE_SHARE_WRITE = 2;
        public const uint OPEN_EXISTING = 3;
        public const uint IOCTL_STORAGE_QUERY_PROPERTY = 0x002D1400;
        public const int JobObjectBasicAndIoAccountingInformation = 8;
        public const uint SYNCHRONIZE = 0x00100000;
        public const uint PROCESS_QUERY_LIMITED_INFORMATION = 0x00001000;
        public const uint WAIT_OBJECT_0 = 0x00000000;
        public static readonly IntPtr INVALID_HANDLE_VALUE = new IntPtr(-1);

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Auto)]
        public struct MEMORYSTATUSEX {
            public uint dwLength;
            public uint dwMemoryLoad;
            public ulong ullTotalPhys;
            public ulong ullAvailPhys;
            public ulong ullTotalPageFile;
            public ulong ullAvailPageFile;
            public ulong ullTotalVirtual;
            public ulong ullAvailVirtual;
            public ulong ullAvailExtendedVirtual;
        }

        [DllImport("kernel32.dll", CharSet = CharSet.Auto, SetLastError = true)]
        public static extern bool GlobalMemoryStatusEx(ref MEMORYSTATUSEX lpBuffer);

        public static bool ProbeSystemMemory(out ulong totalPhys, out ulong availPhys, out ulong totalPageFile, out ulong availPageFile) {
            totalPhys = 0;
            availPhys = 0;
            totalPageFile = 0;
            availPageFile = 0;
            try {
                var st = new MEMORYSTATUSEX();
                st.dwLength = (uint)Marshal.SizeOf(typeof(MEMORYSTATUSEX));
                if (GlobalMemoryStatusEx(ref st)) {
                    totalPhys = st.ullTotalPhys;
                    availPhys = st.ullAvailPhys;
                    totalPageFile = st.ullTotalPageFile;
                    availPageFile = st.ullAvailPageFile;
                    return true;
                }
            } catch { }
            return false;
        }

        [DllImport("kernel32.dll")]
        public static extern IntPtr GetCurrentProcess();

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool DuplicateHandle(
            IntPtr hSourceProcessHandle,
            IntPtr hSourceHandle,
            IntPtr hTargetProcessHandle,
            out IntPtr lpTargetHandle,
            uint dwDesiredAccess,
            bool bInheritHandle,
            uint dwOptions);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern uint WaitForSingleObject(IntPtr hHandle, uint dwMilliseconds);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool GetExitCodeProcess(IntPtr hProcess, out uint lpExitCode);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool GetProcessIoCounters(IntPtr hProcess, out IO_COUNTERS lpIoCounters);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool GetProcessTimes(IntPtr hProcess, out long creation, out long exit, out long kernel, out long user);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool GetThreadTimes(IntPtr hThread, out long creation, out long exit, out long kernel, out long user);

        [DllImport("kernel32.dll")]
        public static extern IntPtr GetCurrentThread();

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        public static extern IntPtr CreateJobObjectW(IntPtr lpJobAttributes, string lpName);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool AssignProcessToJobObject(IntPtr hJob, IntPtr hProcess);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool QueryInformationJobObject(
            IntPtr hJob,
            int JobObjectInformationClass,
            out JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION lpJobObjectInformation,
            uint cbJobObjectInformationLength,
            out uint lpReturnLength);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool TerminateJobObject(IntPtr hJob, uint uExitCode);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool CloseHandle(IntPtr hObject);

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        public static extern IntPtr CreateFileW(
            string lpFileName,
            uint dwDesiredAccess,
            uint dwShareMode,
            IntPtr lpSecurityAttributes,
            uint dwCreationDisposition,
            uint dwFlagsAndAttributes,
            IntPtr hTemplateFile);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool DeviceIoControl(
            IntPtr hDevice,
            uint dwIoControlCode,
            ref STORAGE_PROPERTY_QUERY lpInBuffer,
            uint nInBufferSize,
            out DEVICE_SEEK_PENALTY_DESCRIPTOR lpOutBuffer,
            uint nOutBufferSize,
            out uint lpBytesReturned,
            IntPtr lpOverlapped);

        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool DeviceIoControl(
            IntPtr hDevice,
            uint dwIoControlCode,
            ref STORAGE_PROPERTY_QUERY lpInBuffer,
            uint nInBufferSize,
            [Out] byte[] lpOutBuffer,
            uint nOutBufferSize,
            out uint lpBytesReturned,
            IntPtr lpOverlapped);

        public static void ProbeDriveStorageKind(string path, out string kind, out bool isHdd, out string detail) {
            kind = "Unknown";
            isHdd = false;
            detail = "";
            try {
                string root = Path.GetPathRoot(Path.GetFullPath(path));
                if (string.IsNullOrEmpty(root) || root.Length < 2 || root[1] != ':') return;
                string devPath = @"\\.\" + root.Substring(0, 2);
                IntPtr h = CreateFileW(devPath, 0, FILE_SHARE_READ | FILE_SHARE_WRITE, IntPtr.Zero, OPEN_EXISTING, 0, IntPtr.Zero);
                if (h == INVALID_HANDLE_VALUE || h == IntPtr.Zero) return;
                try {
                    bool? seekPenalty = null;
                    var qSeek = new STORAGE_PROPERTY_QUERY { PropertyId = 7, QueryType = 0 };
                    DEVICE_SEEK_PENALTY_DESCRIPTOR seekDesc;
                    uint ret = 0;
                    if (DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, ref qSeek, (uint)Marshal.SizeOf(typeof(STORAGE_PROPERTY_QUERY)),
                        out seekDesc, (uint)Marshal.SizeOf(typeof(DEVICE_SEEK_PENALTY_DESCRIPTOR)), out ret, IntPtr.Zero)) {
                        seekPenalty = seekDesc.IncursSeekPenalty;
                    }
                    int busType = -1;
                    var qDev = new STORAGE_PROPERTY_QUERY { PropertyId = 0, QueryType = 0 };
                    byte[] buf = new byte[1024];
                    if (DeviceIoControl(h, IOCTL_STORAGE_QUERY_PROPERTY, ref qDev, (uint)Marshal.SizeOf(typeof(STORAGE_PROPERTY_QUERY)),
                        buf, (uint)buf.Length, out ret, IntPtr.Zero) && ret >= 32) {
                        busType = BitConverter.ToInt32(buf, 28);
                    }
                    string busName = busType == 17 ? "NVMe" : (busType == 11 ? "SATA" : (busType == 7 ? "USB" : (busType == 10 ? "SAS" : (busType == 8 ? "RAID" : ("Bus" + busType)))));
                    if (seekPenalty.HasValue && seekPenalty.Value) {
                        kind = "HDD";
                        isHdd = true;
                    } else if (busType == 17) {
                        kind = "NVMe";
                        isHdd = false;
                    } else if (seekPenalty.HasValue && !seekPenalty.Value) {
                        kind = "SSD";
                        isHdd = false;
                    }
                    detail = string.Format("drive={0} bus={1}({2}) seek_penalty={3}",
                        root.Substring(0, 2), busName, busType, seekPenalty.HasValue ? (seekPenalty.Value ? "1" : "0") : "unknown");
                } finally {
                    CloseHandle(h);
                }
            } catch { }
        }
    }

    internal sealed class ProfileMetric {
        public int Step;
        public string Kind;
        public string Name;
        public double WallSec;
        public double CpuUserSec;
        public double CpuKernelSec;
        public ulong ReadBytes;
        public ulong WriteBytes;
        public ulong ReadOps;
        public ulong WriteOps;
        public string Priority;
        public double CpuTotalSec { get { return CpuUserSec + CpuKernelSec; } }
    }

    internal sealed class VerifiedGate {
        private readonly object _lock = new object();
        private readonly HashSet<string> _verified = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        private bool _allDone;
        private Exception _error;

        private static string Norm(string rel) {
            return (rel ?? "").Trim().Replace('\\', '/');
        }

        public void MarkVerified(string rel) {
            string k = Norm(rel);
            if (k.Length == 0) return;
            lock (_lock) {
                _verified.Add(k);
                Monitor.PulseAll(_lock);
            }
        }

        public void MarkAllDone() {
            lock (_lock) {
                _allDone = true;
                Monitor.PulseAll(_lock);
            }
        }

        public void MarkFailed(Exception ex) {
            lock (_lock) {
                if (_error == null) _error = ex ?? new InvalidOperationException("文件校验失败");
                Monitor.PulseAll(_lock);
            }
        }

        public void PulseCancel() {
            lock (_lock) {
                Monitor.PulseAll(_lock);
            }
        }

        public void WaitFor(string rel, Func<bool> isCanceled) {
            string k = Norm(rel);
            lock (_lock) {
                while (!_allDone && !_verified.Contains(k)) {
                    if (_error != null) throw new InvalidOperationException(_error.Message, _error);
                    if (isCanceled != null && isCanceled()) throw new OperationCanceledException();
                    Monitor.Wait(_lock, 250);
                }
                if (_error != null) throw new InvalidOperationException(_error.Message, _error);
                if (isCanceled != null && isCanceled()) throw new OperationCanceledException();
            }
        }

        public void WaitForAll(Func<bool> isCanceled) {
            lock (_lock) {
                while (!_allDone) {
                    if (_error != null) throw new InvalidOperationException(_error.Message, _error);
                    if (isCanceled != null && isCanceled()) throw new OperationCanceledException();
                    Monitor.Wait(_lock, 250);
                }
                if (_error != null) throw new InvalidOperationException(_error.Message, _error);
                if (isCanceled != null && isCanceled()) throw new OperationCanceledException();
            }
        }
    }

    internal sealed class InputEntry {
        public string RelPath;
        public long Bytes;
        public string Sha256;
    }

    internal sealed class AdapterInfo {
        public bool Ok;
        public string Name;
        public string VendorHex;
        public string DeviceHex;
        public string DriverHex;
        public string DriverVersion;
        public int Wave;
        public long VramMb;
        public string ViewHeapHr;
        public bool Rebar;
        public string Missing;
        public string RawReport;
        public string ProbeError;

        public bool IsNvidia {
            get { return string.Equals(VendorHex, "0x10de", StringComparison.OrdinalIgnoreCase); }
        }
        public bool IsAmd {
            get { return string.Equals(VendorHex, "0x1002", StringComparison.OrdinalIgnoreCase); }
        }
        public string AdapterId {
            get { return (VendorHex ?? "") + ":" + (DeviceHex ?? ""); }
        }
    }

    internal sealed class CpuInfo {
        public bool Parsed;
        public bool Ok;
        public string Brand;
        public string Vendor;
        public string Profile;
        public string Sig;
        public string Missing;
        public string RawLine;

        public string ProfileLabel {
            get {
                return string.Equals(Profile, "native-zen2", StringComparison.OrdinalIgnoreCase)
                    ? "AMD 专用版（Zen 2+ 原生指令）"
                    : "兼容版（Intel/通用 CPU）";
            }
        }
    }

    internal static class Program {
        [STAThread]
        public static int Main(string[] args) {
            // Self-elevated helper mode: ONLY invoked when NVIDIA DRS write requires admin rights
            if (args != null && args.Length >= 2 && string.Equals(args[0], "--apply-nv-profile", StringComparison.OrdinalIgnoreCase)) {
                return RunApplyNvProfileHelper(args[1]);
            }

            // Headless log-export mode for automated verification of Feedback ZIP packing
            if (args != null && args.Length >= 2 && string.Equals(args[0], "--export-logs", StringComparison.OrdinalIgnoreCase)) {
                string rootDir = AppDomain.CurrentDomain.BaseDirectory.TrimEnd('\\', '/');
                string buildDir = (args.Length >= 3 && !string.IsNullOrWhiteSpace(args[2]))
                    ? args[2]
                    : LauncherForm.ResolveSavedBuildDir(rootDir);
                int packed = LauncherForm.ExportFeedbackZipFiles(buildDir, args[1], false, null, null);
                Console.WriteLine(string.Format("EXPORT_OK files={0} zip={1}", packed, args[1]));
                return packed > 0 ? 0 : 1;
            }

            try {
                NativeWin32.SetProcessDpiAwarenessContext(NativeWin32.DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            } catch { }

            string autoSource = null;
            string autoOutput = null;
            bool autoConvert = false;
            bool expandLog = false;
            bool autoExit = false;
            bool autoUpdateApply = false;
            string cliUpdateFeed = null;
            string postUpdateMarker = null;
            string simBinkVendor = null;
            ProcessPriorityClass toolPriority = ProcessPriorityClass.Normal;
            for (int i = 0; i < (args != null ? args.Length : 0); i++) {
                if (string.Equals(args[i], "--source", StringComparison.OrdinalIgnoreCase) && i + 1 < args.Length) {
                    autoSource = args[++i];
                } else if ((string.Equals(args[i], "--output", StringComparison.OrdinalIgnoreCase) ||
                            string.Equals(args[i], "--out", StringComparison.OrdinalIgnoreCase)) && i + 1 < args.Length) {
                    autoOutput = args[++i];
                } else if (string.Equals(args[i], "--auto-convert", StringComparison.OrdinalIgnoreCase)) {
                    autoConvert = true;
                } else if (string.Equals(args[i], "--expand-log", StringComparison.OrdinalIgnoreCase)) {
                    expandLog = true;
                } else if (string.Equals(args[i], "--auto-exit", StringComparison.OrdinalIgnoreCase)) {
                    autoExit = true;
                } else if (string.Equals(args[i], "--auto-update-apply", StringComparison.OrdinalIgnoreCase)) {
                    autoUpdateApply = true;
                } else if (string.Equals(args[i], "--update-feed", StringComparison.OrdinalIgnoreCase) && i + 1 < args.Length) {
                    cliUpdateFeed = args[++i];
                } else if (string.Equals(args[i], "--post-update-marker", StringComparison.OrdinalIgnoreCase) && i + 1 < args.Length) {
                    postUpdateMarker = args[++i];
                } else if (string.Equals(args[i], "--sim-bink-vendor", StringComparison.OrdinalIgnoreCase) && i + 1 < args.Length) {
                    simBinkVendor = args[++i];
                } else if (string.Equals(args[i], "--priority", StringComparison.OrdinalIgnoreCase) && i + 1 < args.Length) {
                    string pStr = args[++i];
                    if (string.Equals(pStr, "Normal", StringComparison.OrdinalIgnoreCase)) {
                        toolPriority = ProcessPriorityClass.Normal;
                    } else if (string.Equals(pStr, "BelowNormal", StringComparison.OrdinalIgnoreCase)) {
                        toolPriority = ProcessPriorityClass.BelowNormal;
                    } else if (string.Equals(pStr, "AboveNormal", StringComparison.OrdinalIgnoreCase)) {
                        toolPriority = ProcessPriorityClass.AboveNormal;
                    }
                }
            }

            var app = new System.Windows.Application();
            app.ShutdownMode = ShutdownMode.OnMainWindowClose;
            var form = new LauncherForm(autoSource, autoOutput, autoConvert, expandLog, autoExit, toolPriority, simBinkVendor, autoUpdateApply, cliUpdateFeed, postUpdateMarker);
            app.MainWindow = form;
            app.Run(form);
            return form.AutoExitCode;
        }

        private static int RunApplyNvProfileHelper(string resultPath) {
            var lines = new List<string>();
            try {
                NvProfile.Apply(delegate(string s) { lines.Add(s); });
                lines.Add("@@NV_OK");
                File.WriteAllLines(resultPath, lines.ToArray(), new UTF8Encoding(false));
                return 0;
            } catch (Exception ex) {
                lines.Add("@@NV_ERR=" + ex.Message);
                try { File.WriteAllLines(resultPath, lines.ToArray(), new UTF8Encoding(false)); } catch { }
                return 1;
            }
        }
    }

    internal sealed partial class LauncherForm : Window {
        private sealed class WpfOwnerWindow : WinForms.IWin32Window {
            private readonly IntPtr _handle;
            public WpfOwnerWindow(Window w) {
                _handle = (w != null) ? new WindowInteropHelper(w).Handle : IntPtr.Zero;
            }
            public IntPtr Handle { get { return _handle; } }
        }
        private const int TotalSteps = 8;
        private const long RequiredTotalBytes = 320L * 1024L * 1024L * 1024L; // 320 GB safe threshold
        private const int MaxLogBoxLines = 80;

        // Weighted step progress shares (sum = 1000) for accurate total bar & ETA
        private static readonly int[] StepWeights = new int[] {
            90,  // 1. SHA-256 verify 88 inputs (~150 GB sequential read)
            320, // 2. RPF9 cook + copy (excl. shaders.rpf) + signature manifest
            180, // 3. TTPF cook (57 archives, ~40 GB)
            150, // 4. G6RG raytracing geometry sidecars (~45 GB)
            110, // 5. Movies (Media Foundation H.264, --scan-dir all RPF9 KB2 videos)
            40,  // 6. Shader compiler + cook-shaders (G6PR shaders.rpf + embedded Sh#1/Sh#2)
            10,  // 7. PE relinker (embeds Sh#1/Sh#2) + DLL sync + NVIDIA DRS profile
            100  // 8. PSO prewarm v6 (106,564 manifest rows -> pso_cache_w{wave}_v6.bin)
        };

        private static readonly string[] CookRpfs = new string[] {
            "data.rpf",
            "textures.rpf",
            "levels.rpf",
            "pack/core_restofworld/core_restofworld.rpf",
            "pack/story000/story000.rpf",
            "pack/story000_restofworld/story000_restofworld.rpf",
            "pack/shared_minigame000/shared_minigame000.rpf"
        };

        private static readonly string[] GeomRpfs = new string[] {
            "data.rpf",
            "levels.rpf",
            "pack/core_restofworld/core_restofworld.rpf",
            "pack/story000/story000.rpf",
            "pack/story000_restofworld/story000_restofworld.rpf",
            "pack/shared_minigame000/shared_minigame000.rpf",
            "packs.rpf"
        };

        private readonly string _rootDir;
        private readonly string _toolsDir;
        private readonly string _scriptsDir;
        private readonly string _pkgAssetsDir;
        private readonly string _pkgOutputCfgPath;
        private string _outputDir = "";
        private string _assetsDir = "";
        private string _buildDir = "";
        private string _embShDir = "";
        private string _checkpointDir = "";
        private string _launcherLogPath = "";
        private string _configPath = "";
        private readonly string _version;
        private readonly int _localBuildSeq;
        private readonly string _inputsCsvPath;
        private readonly string _inputsHash;
        private readonly List<InputEntry> _inputs = new List<InputEntry>();

        private readonly object _logFileLock = new object();
        private readonly List<string> _startupLogBuffer = new List<string>();
        private bool _logFileAttached;
        private readonly object _procLock = new object();
        private readonly object _tokenLock = new object();
        private readonly Queue<string> _recentLogs = new Queue<string>();
        private VerifiedGate _activeGate;

        private AdapterInfo _adapter;
        private CpuInfo _cpu;
        private readonly Dictionary<string, string> _toolHashCache = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        private readonly Dictionary<string, string> _fileHashCache = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        private bool _sourceValid;
        private string _sourceError;
        private string _resolvedExePath;
        private bool _outputValid;
        private string _outputError;
        private bool _outputIsRisky;
        private string _outputRiskReason;
        private bool _outputAutoRecommended;
        private bool _updatingPaths;
        private bool _diskOk;
        private bool _pathLenOk = true;
        private string _pathLenError;
        private bool _busy;
        private volatile bool _cancelRequested;
        private readonly List<Process> _activeChildren = new List<Process>();
        private readonly List<IntPtr> _activeJobs = new List<IntPtr>();
        private readonly object _progressLock = new object();
        private readonly double[] _stepProgress = new double[TotalSteps + 1];
        private readonly string[] _stepActiveLabel = new string[TotalSteps + 1];
        private Thread _workerThread;
        private DateTime _runStartUtc;
        private int _lastTotalPermille;
        private long _lastUiProgressTick;
        private bool _logExpanded;

        private readonly string _autoSource;
        private readonly string _autoOutput;
        private readonly bool _autoConvert;
        private readonly bool _initExpandLog;
        private readonly bool _autoExit;
        private readonly bool _autoUpdateApply;
        private readonly string _cliUpdateFeed;
        private readonly string _postUpdateMarker;
        private readonly ProcessPriorityClass _toolPriority;
        private readonly string _simBinkVendor;
        private string _profileTsvPath = "";
        private readonly object _profileLock = new object();
        private readonly List<ProfileMetric> _profileMetrics = new List<ProfileMetric>();
        private string _targetDriveKind = "Unknown";
        private bool _targetDriveIsHdd;
        private string _targetDriveDetail = "";
        private string _sourceDriveKind = "Unknown";
        private bool _sourceDriveIsHdd;
        private string _sourceDriveDetail = "";
        public int AutoExitCode { get; private set; }

        // Display, KBM & auto-update state (UI controls are defined in LauncherDirectionH.cs)
        private string _displayMode = DefaultDisplayMode;
        private int _deskWidth = 1920;
        private int _deskHeight = 1080;
        private bool _loadingKbmPrefs;
        private double _mouseSensDegPerCount = 0.07;
        private bool _mouseInvertY;
        private bool _autoUpdateEnabled = true;
        private string _customUpdateFeed = "";
        private volatile bool _updateInProgress;
        private volatile bool _updateCancelRequested;
        private readonly object _updateStateLock = new object();
        private UpdateManifest _stagedManifest;
        private string _stagedDir;

        public LauncherForm(string autoSource, string autoOutput, bool autoConvert, bool initExpandLog, bool autoExit, ProcessPriorityClass toolPriority, string simBinkVendor, bool autoUpdateApply, string cliUpdateFeed, string postUpdateMarker) {
            _autoSource = autoSource;
            _autoOutput = autoOutput;
            _autoConvert = autoConvert;
            _initExpandLog = initExpandLog;
            _autoExit = autoExit;
            _autoUpdateApply = autoUpdateApply;
            _cliUpdateFeed = cliUpdateFeed;
            _postUpdateMarker = postUpdateMarker;
            _toolPriority = toolPriority;
            _simBinkVendor = simBinkVendor;

            _rootDir = AppDomain.CurrentDomain.BaseDirectory.TrimEnd('\\', '/');
            _toolsDir = Path.Combine(_rootDir, "tools");
            _scriptsDir = Path.Combine(_rootDir, "scripts");
            _pkgAssetsDir = Path.Combine(_rootDir, "assets");
            _pkgOutputCfgPath = Path.Combine(_rootDir, "launcher_output.txt");
            _inputsCsvPath = Path.Combine(_scriptsDir, "inputs.csv");

            string verPath = Path.Combine(_rootDir, "version.txt");
            _version = File.Exists(verPath) ? File.ReadAllText(verPath, Encoding.UTF8).Trim() : "dev";
            _localBuildSeq = ReadLocalBuildSeqStatic(_rootDir, _version);
            DetectDesktopSize(out _deskWidth, out _deskHeight);

            _inputsHash = File.Exists(_inputsCsvPath) ? ComputeFileSha256(_inputsCsvPath, null) : "";
            LoadInputsCsv();

            InitializeUi();
            AppendLog(string.Format("=== doomsday 安装与启动器启动 (版本 {0}) ===", _version));
            AppendLog("启动器目录: " + _rootDir);
            AppendLog(string.Format("[ENV] LogicalCPUs={0} ToolPriority={1}",
                Environment.ProcessorCount, _toolPriority));
            try {
                string selfExe = Process.GetCurrentProcess().MainModule.FileName;
                string selfHash = (!string.IsNullOrEmpty(selfExe) && File.Exists(selfExe)) ? ComputeFileSha256(selfExe, null) : "";
                AppendLog(string.Format("[BUILD_BIND] version={0} launcher_exe_sha256={1} rpf9_cooker_sha256={2} bink_cooker_sha256={3} pso_prewarm_sha256={4}",
                    _version, selfHash, GetToolSha256("rpf9_cooker.exe"), GetToolSha256("bink_cooker.exe"), GetToolSha256("pso_prewarm.exe")));
            } catch { }

            this.Loaded += OnFormLoad;
            this.ContentRendered += OnFormContentRendered;
            this.Closing += OnFormClosing;
            this.Closed += delegate { _isClosingOrClosed = true; };
        }

        private void OnFormLoad(object sender, EventArgs e) {
            string captureDir = Environment.GetEnvironmentVariable("GTA6_LAUNCHER_CAPTURE_DIR");
            bool isCaptureDiag = !string.IsNullOrWhiteSpace(captureDir);

            _updatingPaths = true;
            try {
                if (!string.IsNullOrEmpty(_autoSource)) {
                    _txtSource.Text = _autoSource;
                } else if (!isCaptureDiag) {
                    LoadSavedSourceConfig();
                }

                string initOut = isCaptureDiag ? "" : DetermineInitialOutputDir((_txtSource.Text ?? "").Trim());
                _txtOutput.Text = initOut ?? "";
            } finally {
                _updatingPaths = false;
            }

            if (!isCaptureDiag) {
                CleanupOldUpdateArtifacts();
                ProbeGpu();
                ProbeRamInfo();
                ValidateOutputFolder();
                LoadLauncherPrefs();
                // If output folder is an existing install and source is still empty, restore source from output\build\launcher_config.txt
                if (_outputValid && string.IsNullOrWhiteSpace(_txtSource.Text) && File.Exists(_configPath)) {
                    try {
                        string saved = File.ReadAllText(_configPath, Encoding.UTF8).Trim();
                        if (!string.IsNullOrEmpty(saved) && Directory.Exists(saved)) {
                            _updatingPaths = true;
                            _txtSource.Text = saved;
                            _updatingPaths = false;
                        }
                    } catch { }
                }
                ValidateSourceFolder();
                RefreshUiState();
            }

            if (_autoConvert && _outputValid) {
                EnsureOutputDirsReady();
            }

            UpdateAmbientAnimationState();

            if (_initExpandLog && !_logExpanded) {
                SwitchTab(LauncherTab.Log, false);
            }

            if (isCaptureDiag) {
                return;
            }

            if (!string.IsNullOrEmpty(_postUpdateMarker)) {
                try {
                    string selfExe = Process.GetCurrentProcess().MainModule.FileName;
                    string selfHash = (!string.IsNullOrEmpty(selfExe) && File.Exists(selfExe)) ? ComputeFileSha256(selfExe, null) : "";
                    string body = string.Format(CultureInfo.InvariantCulture,
                        "version={0}\nseq={1}\nexe_sha256={2}\nroot={3}\n",
                        _version, _localBuildSeq, selfHash, _rootDir);
                    Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(_postUpdateMarker)));
                    File.WriteAllText(_postUpdateMarker, body, new UTF8Encoding(false));
                    AppendLog("[UPDATE] POST_UPDATE_MARKER written: " + _postUpdateMarker);
                } catch (Exception ex) {
                    AppendLog("[UPDATE] POST_UPDATE_MARKER failed: " + ex.Message);
                    AutoExitCode = 1;
                }
                this.Dispatcher.BeginInvoke(new Action(delegate { this.Close(); }));
                return;
            }

            if (_autoUpdateApply) {
                StartUpdateCheck(true, true);
                return;
            }

            if (_autoConvert) {
                if (_btnConvert.IsEnabled) {
                    OnConvertClicked(this, EventArgs.Empty);
                } else if (_autoExit) {
                    AutoExitCode = IsConversionDone() ? 0 : 1;
                    AppendLog("[AUTO_EXIT] Convert button not enabled on load; exiting with code " + AutoExitCode);
                    this.Dispatcher.BeginInvoke(new Action(delegate { this.Close(); }));
                }
            } else if (_autoUpdateEnabled && !_autoExit) {
                StartUpdateCheck(false, false);
            }
        }

        private void OnFormContentRendered(object sender, EventArgs e) {
            string captureDir = Environment.GetEnvironmentVariable("GTA6_LAUNCHER_CAPTURE_DIR");
            if (string.IsNullOrWhiteSpace(captureDir)) return;
            try {
                Directory.CreateDirectory(captureDir);
                // Capture all 7 Direction H visual states cleanly on the hidden desktop
                InjectDemoUiStateForVerification("ready");
                CaptureCurrentVisualToPng(Path.Combine(captureDir, "01_就绪.png"));

                InjectDemoUiStateForVerification("converting");
                CaptureCurrentVisualToPng(Path.Combine(captureDir, "02_转译中.png"));

                InjectDemoUiStateForVerification("config");
                CaptureCurrentVisualToPng(Path.Combine(captureDir, "03_配置与硬件.png"));

                InjectDemoUiStateForVerification("log");
                CaptureCurrentVisualToPng(Path.Combine(captureDir, "04_日志.png"));

                InjectDemoUiStateForVerification("alert");
                CaptureCurrentVisualToPng(Path.Combine(captureDir, "05_告警.png"));

                InjectDemoUiStateForVerification("complete");
                CaptureCurrentVisualToPng(Path.Combine(captureDir, "06_完成可启动.png"));

                // Also capture Help modal overlay on Home stage
                InjectDemoUiStateForVerification("ready");
                SetHelpModalVisible(true, false);
                CaptureCurrentVisualToPng(Path.Combine(captureDir, "07_操作表弹窗.png"));
                SetHelpModalVisible(false, false);

                AutoExitCode = 0;
            } catch (Exception ex) {
                AppendLog("[CAPTURE_DIAG_ERR] " + ex);
                AutoExitCode = 1;
            }
            this.Dispatcher.BeginInvoke(new Action(delegate { this.Close(); }));
        }

        private void OnFormClosing(object sender, CancelEventArgs e) {
            if (_busy) {
                var res = MessageBox.Show(
                    this,
                    "正在执行转译或管线预编译，确定要停止并关闭窗口吗？\n已完成的步骤会保留断点，下次打开可继续。",
                    "确认中断",
                    MessageBoxButton.YesNo,
                    MessageBoxImage.Question);
                if (res != MessageBoxResult.Yes) {
                    e.Cancel = true;
                    return;
                }
                _cancelRequested = true;
                KillActiveChild();
            }
            _updateCancelRequested = true;
            _isClosingOrClosed = true;
        }

        private void OnToggleLogClicked(object sender, EventArgs e) {
            SwitchTab(_currentTab == LauncherTab.Log ? LauncherTab.Home : LauncherTab.Log, true);
        }

        internal const string UserPrefsFolderName = "doomsday";
        internal static readonly string[] LegacyUserPrefsFolderNames = new string[] { "doomsdy", "GTA6NativePC" };

        internal static string GetLocalAppDataRootStatic() {
            try {
                string ov = Environment.GetEnvironmentVariable("GTA6_TEST_LOCALAPPDATA");
                if (!string.IsNullOrWhiteSpace(ov)) return ov.Trim();
            } catch { }
            try {
                return Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            } catch { }
            return null;
        }

        internal static string ReadUserConfigWithLegacyMigrationStatic(string localAppRoot, string fileName, Action<string> logFn) {
            if (string.IsNullOrEmpty(localAppRoot) || string.IsNullOrEmpty(fileName)) return null;
            try {
                string curPath = Path.Combine(localAppRoot, UserPrefsFolderName, fileName);
                if (File.Exists(curPath)) {
                    return File.ReadAllText(curPath, Encoding.UTF8);
                }
                for (int i = 0; i < LegacyUserPrefsFolderNames.Length; i++) {
                    string legacyPath = Path.Combine(localAppRoot, LegacyUserPrefsFolderNames[i], fileName);
                    if (File.Exists(legacyPath)) {
                        string txt = File.ReadAllText(legacyPath, Encoding.UTF8);
                        try {
                            Directory.CreateDirectory(Path.GetDirectoryName(curPath));
                            File.WriteAllText(curPath, txt, new UTF8Encoding(false));
                            if (logFn != null) logFn("[PREFS] 已从旧偏好目录迁移 " + fileName + " -> " + UserPrefsFolderName);
                        } catch { }
                        return txt;
                    }
                }
            } catch { }
            return null;
        }

        private static string GetUserLastSourceConfigPath() {
            string localApp = GetLocalAppDataRootStatic();
            return !string.IsNullOrEmpty(localApp) ? Path.Combine(localApp, UserPrefsFolderName, "last_source.txt") : null;
        }

        internal static string ResolveSavedBuildDir(string rootDir) {
            try {
                string pkgOutCfg = Path.Combine(rootDir, "launcher_output.txt");
                if (File.Exists(pkgOutCfg)) {
                    string saved = File.ReadAllText(pkgOutCfg, Encoding.UTF8).Trim();
                    if (!string.IsNullOrEmpty(saved)) {
                        string bd = Path.Combine(saved, "build");
                        if (Directory.Exists(bd)) return bd;
                    }
                }
            } catch { }
            string localBuild = Path.Combine(rootDir, "build");
            if (Directory.Exists(localBuild)) return localBuild;
            try {
                string rawOut = ReadUserConfigWithLegacyMigrationStatic(GetLocalAppDataRootStatic(), "last_output.txt", null);
                if (!string.IsNullOrEmpty(rawOut)) {
                    string saved = rawOut.Trim();
                    if (!string.IsNullOrEmpty(saved)) {
                        string bd = Path.Combine(saved, "build");
                        if (Directory.Exists(bd)) return bd;
                    }
                }
            } catch { }
            return localBuild;
        }

        private static string GetUserLastOutputConfigPath() {
            string localApp = GetLocalAppDataRootStatic();
            return !string.IsNullOrEmpty(localApp) ? Path.Combine(localApp, UserPrefsFolderName, "last_output.txt") : null;
        }

        internal static string NormalizeDirPath(string dir) {
            if (string.IsNullOrWhiteSpace(dir)) return "";
            try {
                string full = Path.GetFullPath(dir.Trim());
                string root = Path.GetPathRoot(full);
                if (!string.IsNullOrEmpty(root) && string.Equals(full.TrimEnd('\\', '/'), root.TrimEnd('\\', '/'), StringComparison.OrdinalIgnoreCase)) {
                    return root;
                }
                return full.TrimEnd('\\', '/');
            } catch {
                return "";
            }
        }

        internal static bool IsPathOverlapping(string dirA, string dirB) {
            string a = NormalizeDirPath(dirA);
            string b = NormalizeDirPath(dirB);
            if (a.Length == 0 || b.Length == 0) return false;
            string aSlash = a.EndsWith("\\", StringComparison.Ordinal) ? a : (a + "\\");
            string bSlash = b.EndsWith("\\", StringComparison.Ordinal) ? b : (b + "\\");
            return aSlash.StartsWith(bSlash, StringComparison.OrdinalIgnoreCase) ||
                   bSlash.StartsWith(aSlash, StringComparison.OrdinalIgnoreCase);
        }

        internal static bool IsPathInsideOrEqual(string child, string parent) {
            string c = NormalizeDirPath(child);
            string p = NormalizeDirPath(parent);
            if (c.Length == 0 || p.Length == 0) return false;
            string cSlash = c.EndsWith("\\", StringComparison.Ordinal) ? c : (c + "\\");
            string pSlash = p.EndsWith("\\", StringComparison.Ordinal) ? p : (p + "\\");
            return cSlash.StartsWith(pSlash, StringComparison.OrdinalIgnoreCase);
        }

        internal static bool IsRiskyOutputLocation(string dir, out string reason) {
            reason = null;
            string full = NormalizeDirPath(dir);
            if (full.Length == 0) return false;
            try {
                string desk = Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory);
                if (!string.IsNullOrEmpty(desk) && IsPathInsideOrEqual(full, desk)) {
                    reason = "桌面目录";
                    return true;
                }
                string pubDesk = Environment.GetFolderPath(Environment.SpecialFolder.CommonDesktopDirectory);
                if (!string.IsNullOrEmpty(pubDesk) && IsPathInsideOrEqual(full, pubDesk)) {
                    reason = "公共桌面目录";
                    return true;
                }
                string userProf = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
                if (!string.IsNullOrEmpty(userProf)) {
                    string downloads = Path.Combine(userProf, "Downloads");
                    if (IsPathInsideOrEqual(full, downloads)) {
                        reason = "下载目录";
                        return true;
                    }
                }
                foreach (string envName in new[] { "OneDrive", "OneDriveConsumer", "OneDriveCommercial" }) {
                    string od = Environment.GetEnvironmentVariable(envName);
                    if (!string.IsNullOrEmpty(od) && IsPathInsideOrEqual(full, od)) {
                        reason = "OneDrive 同步目录";
                        return true;
                    }
                }
                string tmp = Path.GetTempPath();
                if (!string.IsNullOrEmpty(tmp) && IsPathInsideOrEqual(full, tmp)) {
                    reason = "系统临时目录";
                    return true;
                }
                string sysRoot = Path.GetPathRoot(Environment.SystemDirectory);
                string dirRoot = Path.GetPathRoot(full);
                if (!string.IsNullOrEmpty(sysRoot) && string.Equals(dirRoot, sysRoot, StringComparison.OrdinalIgnoreCase)) {
                    reason = "系统盘 (" + sysRoot.TrimEnd('\\') + ")";
                    return true;
                }
            } catch { }
            return false;
        }

        private static bool HasExistingCookedData(string dir) {
            try {
                string full = NormalizeDirPath(dir);
                if (full.Length == 0 || !Directory.Exists(full)) return false;
                if (File.Exists(Path.Combine(full, "assets", "doomsday.exe"))) return true;
                if (File.Exists(Path.Combine(full, "assets", "pc_rpf9_signatures.tsv"))) return true;
                string ck = Path.Combine(full, "build", "checkpoints");
                if (Directory.Exists(ck) && Directory.GetFiles(ck, "step*.done", SearchOption.TopDirectoryOnly).Length > 0) return true;
            } catch { }
            return false;
        }

        private static string SuggestBestOutputDir(string excludeSourceDir) {
            try {
                string sysRoot = Path.GetPathRoot(Environment.SystemDirectory) ?? "";
                string bestDriveRoot = null;
                int bestTier = -1;
                long bestFree = -1;
                foreach (DriveInfo di in DriveInfo.GetDrives()) {
                    if (!di.IsReady || di.DriveType != DriveType.Fixed) continue;
                    string dr = di.RootDirectory.FullName;
                    if (!string.IsNullOrEmpty(sysRoot) && string.Equals(dr, sysRoot, StringComparison.OrdinalIgnoreCase)) continue;
                    long freeBytes;
                    try { freeBytes = di.AvailableFreeSpace; } catch { continue; }
                    if (freeBytes < RequiredTotalBytes) continue;
                    string kind, detail;
                    bool isHdd;
                    NativeWin32.ProbeDriveStorageKind(dr, out kind, out isHdd, out detail);
                    int tier = string.Equals(kind, "NVMe", StringComparison.OrdinalIgnoreCase) ? 3
                             : (string.Equals(kind, "SSD", StringComparison.OrdinalIgnoreCase) ? 2
                             : (isHdd ? 0 : 1));
                    if (tier > bestTier || (tier == bestTier && freeBytes > bestFree)) {
                        bestTier = tier;
                        bestFree = freeBytes;
                        bestDriveRoot = dr;
                    }
                }
                if (!string.IsNullOrEmpty(bestDriveRoot)) {
                    string cand = Path.Combine(bestDriveRoot, "doomsday");
                    if (!IsPathOverlapping(cand, excludeSourceDir)) return cand;
                    cand = Path.Combine(bestDriveRoot, "doomsday-pc");
                    if (!IsPathOverlapping(cand, excludeSourceDir)) return cand;
                }
            } catch { }
            return null;
        }

        private string DetermineInitialOutputDir(string currentSourceDir) {
            _outputAutoRecommended = false;
            if (!string.IsNullOrEmpty(_autoOutput)) {
                return _autoOutput.Trim();
            }
            if (_autoConvert) {
                return _rootDir;
            }
            // 1. Per-launcher saved output directory
            try {
                if (File.Exists(_pkgOutputCfgPath)) {
                    string saved = File.ReadAllText(_pkgOutputCfgPath, Encoding.UTF8).Trim();
                    if (!string.IsNullOrEmpty(saved)) {
                        string root = Path.GetPathRoot(saved);
                        if (!string.IsNullOrEmpty(root) && Directory.Exists(root)) {
                            AppendLog("[UX] 已恢复本启动器上次使用的转译目录: " + saved);
                            return saved;
                        }
                    }
                }
            } catch { }
            // 2. Existing in-place cooked install in launcher directory (seamless upgrade)
            if (HasExistingCookedData(_rootDir)) {
                return _rootDir;
            }
            // 3. Global last-used output directory (seamless upgrade even when extracting new zip to Desktop)
            try {
                string rawOut = ReadUserConfigWithLegacyMigrationStatic(GetLocalAppDataRootStatic(), "last_output.txt", AppendLog);
                if (!string.IsNullOrEmpty(rawOut)) {
                    string saved = rawOut.Trim();
                    if (!string.IsNullOrEmpty(saved)) {
                        string root = Path.GetPathRoot(saved);
                        if (!string.IsNullOrEmpty(root) && Directory.Exists(root) &&
                            (HasExistingCookedData(saved) || Directory.Exists(saved))) {
                            AppendLog("[UX] 已自动关联上次使用的游戏转译目录: " + saved);
                            return saved;
                        }
                    }
                }
            } catch { }
            // 4. If launcher itself is already in a clean, short, non-system location with >= 320 GB free, default to it
            string riskReason;
            bool pkgRisky = IsRiskyOutputLocation(_rootDir, out riskReason);
            bool pkgPathOk = Encoding.UTF8.GetByteCount(Path.Combine(_rootDir, "assets").Replace('\\', '/') + "/") < 120 &&
                             Encoding.UTF8.GetByteCount(Path.Combine(_rootDir, "build", "temp") + "\\") < 240;
            long pkgFree = 0;
            try {
                string pr = Path.GetPathRoot(_rootDir);
                if (!string.IsNullOrEmpty(pr)) pkgFree = new DriveInfo(pr).AvailableFreeSpace;
            } catch { }
            if (!pkgRisky && pkgPathOk && pkgFree >= RequiredTotalBytes) {
                return _rootDir;
            }
            // 5. Launcher is on Desktop / Downloads / C: system drive / low space / long path -> recommend spacious non-system drive!
            string suggested = SuggestBestOutputDir(currentSourceDir);
            if (!string.IsNullOrEmpty(suggested)) {
                _outputAutoRecommended = true;
                AppendLog(string.Format("[UX] 检测到启动器位于 {0}，已自动推荐独立转译目录: {1}",
                    pkgRisky ? riskReason : "空间或路径受限目录", suggested));
                return suggested;
            }
            AppendLog(string.Format("[UX] 检测到启动器位于 {0} 且无其他 >=320 GB 非系统盘，等待用户手动选择转译目录",
                pkgRisky ? riskReason : "空间或路径受限目录"));
            return "";
        }

        private bool IsQuickSourceDirMatch(string dir) {
            try {
                if (string.IsNullOrEmpty(dir) || !Directory.Exists(dir)) return false;
                string full = Path.GetFullPath(dir).TrimEnd('\\', '/');
                if (IsPathOverlapping(full, _rootDir)) {
                    return false;
                }
                if (!string.IsNullOrEmpty(_outputDir) && IsPathOverlapping(full, _outputDir)) {
                    return false;
                }
                if (!File.Exists(Path.Combine(full, "shaders.rpf"))) return false;
                if (!File.Exists(Path.Combine(full, "levels.rpf"))) return false;
                return File.Exists(Path.Combine(full, "game_scarlett_master.exe.bak")) ||
                       File.Exists(Path.Combine(full, "game_scarlett_master.exe"));
            } catch {
                return false;
            }
        }

        private string TryAutoDetectSourceDir() {
            var sw = Stopwatch.StartNew();
            const long BudgetMs = 400;
            var skipNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase) {
                "Windows", "Program Files", "Program Files (x86)", "ProgramData", "Users",
                "$Recycle.Bin", "System Volume Information", "PerfLogs", "Recovery",
                "MSOCache", ".git", "node_modules", "build", "assets"
            };
            var visited = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

            // 1. Check parent and sibling folders around the launcher package first (instant)
            try {
                string parent = Path.GetDirectoryName(_rootDir);
                if (!string.IsNullOrEmpty(parent) && Directory.Exists(parent)) {
                    if (IsQuickSourceDirMatch(parent)) return parent;
                    foreach (string sib in Directory.GetDirectories(parent)) {
                        if (sw.ElapsedMilliseconds > BudgetMs) return null;
                        if (visited.Add(sib) && IsQuickSourceDirMatch(sib)) return sib;
                    }
                }
            } catch { }

            // 2. Bounded depth<=2 scan on fixed local drives (zero hardcoded paths/usernames)
            try {
                foreach (DriveInfo di in DriveInfo.GetDrives()) {
                    if (sw.ElapsedMilliseconds > BudgetMs) return null;
                    if (!di.IsReady || di.DriveType != DriveType.Fixed) continue;
                    string root = di.RootDirectory.FullName;
                    string[] lvl1;
                    try { lvl1 = Directory.GetDirectories(root); } catch { continue; }
                    foreach (string d1 in lvl1) {
                        if (sw.ElapsedMilliseconds > BudgetMs) return null;
                        string n1 = Path.GetFileName(d1);
                        if (string.IsNullOrEmpty(n1) || n1[0] == '$' || skipNames.Contains(n1)) continue;
                        if (visited.Add(d1) && IsQuickSourceDirMatch(d1)) return d1;
                        string[] lvl2;
                        try { lvl2 = Directory.GetDirectories(d1); } catch { continue; }
                        foreach (string d2 in lvl2) {
                            if (sw.ElapsedMilliseconds > BudgetMs) return null;
                            string n2 = Path.GetFileName(d2);
                            if (string.IsNullOrEmpty(n2) || n2[0] == '$' || skipNames.Contains(n2)) continue;
                            if (visited.Add(d2) && IsQuickSourceDirMatch(d2)) return d2;
                        }
                    }
                }
            } catch { }
            return null;
        }

        private void LoadSavedSourceConfig() {
            try {
                string legacyCfg = Path.Combine(_rootDir, "build", "launcher_config.txt");
                if (File.Exists(legacyCfg)) {
                    string saved = File.ReadAllText(legacyCfg, Encoding.UTF8).Trim();
                    if (!string.IsNullOrEmpty(saved) && Directory.Exists(saved)) {
                        _txtSource.Text = saved;
                        return;
                    }
                }
            } catch { }
            try {
                string rawSrc = ReadUserConfigWithLegacyMigrationStatic(GetLocalAppDataRootStatic(), "last_source.txt", AppendLog);
                if (!string.IsNullOrEmpty(rawSrc)) {
                    string saved = rawSrc.Trim();
                    if (!string.IsNullOrEmpty(saved) && Directory.Exists(saved)) {
                        _txtSource.Text = saved;
                        AppendLog("[UX] 已自动恢复上次使用的原件目录");
                        return;
                    }
                }
            } catch { }
            if (!HasExistingCookedData(_rootDir)) {
                string detected = TryAutoDetectSourceDir();
                if (!string.IsNullOrEmpty(detected)) {
                    _txtSource.Text = detected;
                    AppendLog("[UX] 已自动探测到本机 1.0.2.1 原件目录");
                }
            }
        }

        private void SaveSourceConfig(string sourceDir) {
            if (_autoConvert) return;
            try {
                if (!string.IsNullOrEmpty(_configPath) && Directory.Exists(_buildDir)) {
                    File.WriteAllText(_configPath, sourceDir ?? "", new UTF8Encoding(false));
                }
            } catch { }
            try {
                string userCfg = GetUserLastSourceConfigPath();
                if (!string.IsNullOrEmpty(userCfg) && !string.IsNullOrEmpty(sourceDir)) {
                    Directory.CreateDirectory(Path.GetDirectoryName(userCfg));
                    File.WriteAllText(userCfg, sourceDir, new UTF8Encoding(false));
                }
            } catch { }
        }

        private void SaveOutputConfig(string outputDir) {
            if (_autoConvert || string.IsNullOrWhiteSpace(outputDir)) return;
            try {
                File.WriteAllText(_pkgOutputCfgPath, outputDir, new UTF8Encoding(false));
            } catch { }
            try {
                string userOut = GetUserLastOutputConfigPath();
                if (!string.IsNullOrEmpty(userOut)) {
                    Directory.CreateDirectory(Path.GetDirectoryName(userOut));
                    File.WriteAllText(userOut, outputDir, new UTF8Encoding(false));
                }
            } catch { }
        }

        private void EnsureOutputDirsReady() {
            if (!_outputValid || string.IsNullOrEmpty(_outputDir)) {
                throw new InvalidOperationException("请先选择有效的游戏转译目录。");
            }
            Directory.CreateDirectory(_outputDir);
            Directory.CreateDirectory(_assetsDir);
            Directory.CreateDirectory(_buildDir);
            Directory.CreateDirectory(_checkpointDir);
            try {
                string verPath = Path.Combine(_rootDir, "version.txt");
                if (File.Exists(verPath)) {
                    File.Copy(verPath, Path.Combine(_buildDir, "version.txt"), true);
                }
            } catch { }
            lock (_logFileLock) {
                if (!_logFileAttached && !string.IsNullOrEmpty(_launcherLogPath)) {
                    try {
                        if (_startupLogBuffer.Count > 0) {
                            File.AppendAllLines(_launcherLogPath, _startupLogBuffer.ToArray(), new UTF8Encoding(false));
                        }
                        _logFileAttached = true;
                    } catch { }
                }
            }
            AppendLog("转译输出目录: " + _outputDir + string.Format(" (TargetDrive={0} {1})", _targetDriveKind, _targetDriveDetail));
        }

        private void SyncRuntimeDllsToOutputAssets() {
            if (string.IsNullOrEmpty(_assetsDir)) {
                throw new InvalidOperationException("未设置游戏转译目录。");
            }
            SyncRuntimeDllsStatic(_pkgAssetsDir, _assetsDir, AppendLog);
        }

        internal static void SyncRuntimeDllsStatic(string pkgAssetsDir, string dstAssetsDir, Action<string> logFn) {
            if (string.IsNullOrEmpty(dstAssetsDir)) {
                throw new InvalidOperationException("未设置游戏转译目录。");
            }
            string srcAssets = NormalizeDirPath(pkgAssetsDir);
            string dstAssets = NormalizeDirPath(dstAssetsDir);
            string[] requiredDlls = new string[] { "doomsday_native.dll", "doomsday_platform.dll" };
            string[] optionalDlls = new string[] { "amd_fidelityfx_dx12.dll" };

            string pkgRoot = Path.GetDirectoryName(srcAssets);
            string agilitySrc = string.IsNullOrEmpty(pkgRoot) ? null : Path.Combine(pkgRoot, "d3d12", "D3D12Core.dll");
            if (string.IsNullOrEmpty(agilitySrc) || !File.Exists(agilitySrc)) {
                throw new InvalidOperationException("缺少 D3D12 Agility SDK 运行库 d3d12\\D3D12Core.dll，请重新完整解压测试包。");
            }

            Directory.CreateDirectory(dstAssets);
            if (string.Equals(srcAssets, dstAssets, StringComparison.OrdinalIgnoreCase)) {
                foreach (string dll in requiredDlls) {
                    if (!File.Exists(Path.Combine(dstAssets, dll))) {
                        throw new InvalidOperationException("缺少核心运行库 assets\\" + dll + "，请重新完整解压测试包。");
                    }
                }
            } else {
                foreach (string dll in requiredDlls) {
                    string src = Path.Combine(srcAssets, dll);
                    if (!File.Exists(src)) {
                        throw new InvalidOperationException("缺少核心运行库 assets\\" + dll + "，请重新完整解压测试包。");
                    }
                    SyncSingleFileByHashStatic(src, Path.Combine(dstAssets, dll), dll, logFn);
                }
                foreach (string dll in optionalDlls) {
                    string src = Path.Combine(srcAssets, dll);
                    if (File.Exists(src)) {
                        SyncSingleFileByHashStatic(src, Path.Combine(dstAssets, dll), dll, logFn);
                    }
                }
            }

            string dstD3d12Dir = Path.Combine(dstAssets, "d3d12");
            Directory.CreateDirectory(dstD3d12Dir);
            SyncSingleFileByHashStatic(agilitySrc, Path.Combine(dstD3d12Dir, "D3D12Core.dll"), @"d3d12\D3D12Core.dll", logFn);
        }

        private static void SyncSingleFileByHashStatic(string srcPath, string dstPath, string label, Action<string> logFn) {
            bool same = false;
            try {
                if (File.Exists(dstPath)) {
                    var sFi = new FileInfo(srcPath);
                    var dFi = new FileInfo(dstPath);
                    if (sFi.Length == dFi.Length) {
                        same = string.Equals(ComputeFileSha256(srcPath, null), ComputeFileSha256(dstPath, null), StringComparison.OrdinalIgnoreCase);
                    }
                }
            } catch { same = false; }
            if (same) return;

            string tmp = dstPath + ".sync_tmp";
            if (File.Exists(tmp)) File.Delete(tmp);
            File.Copy(srcPath, tmp, true);
            if (File.Exists(dstPath)) File.Delete(dstPath);
            File.Move(tmp, dstPath);
            if (logFn != null) logFn("[SYNC_DLL] 已同步运行库至转译目录: " + label + " -> " + dstPath);
        }

        private void LoadInputsCsv() {
            _inputs.Clear();
            foreach (var entry in LoadInputsCsvFromFile(_inputsCsvPath)) {
                _inputs.Add(entry);
            }
        }

        internal static List<InputEntry> LoadInputsCsvFromFile(string csvPath) {
            var result = new List<InputEntry>();
            if (string.IsNullOrEmpty(csvPath) || !File.Exists(csvPath)) return result;
            foreach (string rawLine in File.ReadAllLines(csvPath, Encoding.UTF8)) {
                string line = rawLine.Trim().TrimStart('\uFEFF');
                if (line.Length == 0 || line.StartsWith("\"path\"", StringComparison.OrdinalIgnoreCase) || line.StartsWith("path,", StringComparison.OrdinalIgnoreCase)) {
                    continue;
                }
                string[] cols = ParseCsvRow(line);
                if (cols.Length >= 3) {
                    long sz;
                    if (long.TryParse(cols[1], NumberStyles.Integer, CultureInfo.InvariantCulture, out sz)) {
                        result.Add(new InputEntry {
                            RelPath = cols[0],
                            Bytes = sz,
                            Sha256 = cols[2].Trim().ToUpperInvariant()
                        });
                    }
                }
            }
            return result;
        }

        internal static List<string> GetExpectedTtpfRelPathsStatic(IEnumerable<InputEntry> inputs) {
            var result = new List<string>();
            if (inputs == null) return result;
            foreach (var it in inputs) {
                if (it == null || string.IsNullOrEmpty(it.RelPath)) continue;
                string rel = it.RelPath.Replace('\\', '/').Trim();
                if (rel.EndsWith(".ttpf", StringComparison.OrdinalIgnoreCase)) {
                    result.Add(rel);
                }
            }
            return result;
        }

        private static string[] ParseCsvRow(string line) {
            var list = new List<string>();
            var sb = new StringBuilder();
            bool inQuotes = false;
            for (int i = 0; i < line.Length; i++) {
                char ch = line[i];
                if (ch == '"') {
                    inQuotes = !inQuotes;
                } else if (ch == ',' && !inQuotes) {
                    list.Add(sb.ToString());
                    sb.Length = 0;
                } else {
                    sb.Append(ch);
                }
            }
            list.Add(sb.ToString());
            return list.ToArray();
        }

        internal static bool CheckInstallPathLengthStatic(string assetsDir, string buildDir, out string error) {
            error = null;
            if (string.IsNullOrEmpty(assetsDir) || string.IsNullOrEmpty(buildDir)) {
                return true;
            }
            int assetsUtf8 = Encoding.UTF8.GetByteCount(assetsDir.Replace('\\', '/') + "/");
            int tempUtf8 = Encoding.UTF8.GetByteCount(Path.Combine(buildDir, "temp") + "\\");
            if (assetsUtf8 >= 120 || tempUtf8 >= 240) {
                error = string.Format(
                    "当前游戏转译目录路径过长（assets 路径 {0} 字节，上限 119 字节），请点击“浏览…”改选更短的目录（例如 E:\\Game）。",
                    assetsUtf8);
                return false;
            }
            return true;
        }

        private void CheckInstallPathLength() {
            string err;
            _pathLenOk = CheckInstallPathLengthStatic(_assetsDir, _buildDir, out err);
            _pathLenError = err;
        }

        private void ProbeGpu() {
            _adapter = new AdapterInfo();
            _cpu = new CpuInfo();
            string probeExe = Path.Combine(_toolsDir, "adapter_probe.exe");
            if (!File.Exists(probeExe)) {
                _adapter.Ok = false;
                _adapter.ProbeError = "未找到 tools\\adapter_probe.exe，压缩包可能解压不完整。";
                UpdateGpuLabel();
                UpdateCpuLabel();
                return;
            }
            string agilityDll = Path.Combine(_rootDir, "d3d12", "D3D12Core.dll");
            if (!File.Exists(agilityDll)) {
                AppendLog("[GPU] 警告：缺少 d3d12\\D3D12Core.dll（D3D12 Agility SDK），请重新完整解压测试包。");
            }
            try {
                var psi = new ProcessStartInfo();
                psi.FileName = probeExe;
                psi.Arguments = "--launch-check";
                psi.WorkingDirectory = _rootDir;
                psi.UseShellExecute = false;
                psi.CreateNoWindow = true;
                psi.RedirectStandardOutput = true;
                psi.RedirectStandardError = true;
                psi.StandardOutputEncoding = Encoding.UTF8;
                psi.StandardErrorEncoding = Encoding.UTF8;

                var sb = new StringBuilder();
                using (var proc = Process.Start(psi)) {
                    string stdout = proc.StandardOutput.ReadToEnd();
                    string stderr = proc.StandardError.ReadToEnd();
                    proc.WaitForExit();
                    sb.Append(stdout);
                    if (!string.IsNullOrEmpty(stderr)) sb.AppendLine(stderr);
                    _adapter.RawReport = sb.ToString();
                    foreach (string ln in _adapter.RawReport.Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries)) {
                        if (ln.StartsWith("@@CPU ", StringComparison.Ordinal)) {
                            AppendLog("[CPU] " + ln);
                            ParseCpuLine(ln.Substring("@@CPU ".Length), _cpu);
                        } else if (ln.StartsWith("CPU:", StringComparison.Ordinal)) {
                            AppendLog("[CPU] " + ln);
                        } else {
                            AppendLog("[GPU] " + ln);
                            if (ln.StartsWith("@@ADAPTER ", StringComparison.Ordinal)) {
                                ParseAdapterLine(ln.Substring("@@ADAPTER ".Length), _adapter);
                            }
                        }
                    }
                    if (string.IsNullOrEmpty(_adapter.Name) && proc.ExitCode != 0) {
                        _adapter.Ok = false;
                        _adapter.ProbeError = "显卡检测失败（退出码 " + proc.ExitCode + "），请查看日志。";
                    }
                }
            } catch (Exception ex) {
                _adapter.Ok = false;
                _adapter.ProbeError = "无法启动硬件检测：" + ex.Message;
                AppendLog("ERROR ProbeGpu: " + ex);
            }
            if (_cpu.Parsed) {
                AppendLog(string.Format("[CPU] 型号={0} | 版本选择={1} ({2}) | 签名={3}",
                    _cpu.Brand, _cpu.ProfileLabel, _cpu.Profile, _cpu.Sig));
            }
            UpdateGpuLabel();
            UpdateCpuLabel();
        }

        private static void ParseCpuLine(string payload, CpuInfo info) {
            info.Parsed = true;
            info.RawLine = payload;
            foreach (string part in payload.Split('|')) {
                int eq = part.IndexOf('=');
                if (eq <= 0) continue;
                string k = part.Substring(0, eq).Trim();
                string v = part.Substring(eq + 1).Trim();
                if (k == "ok") info.Ok = (v == "1");
                else if (k == "brand") info.Brand = v;
                else if (k == "vendor") info.Vendor = v;
                else if (k == "profile") info.Profile = v;
                else if (k == "sig") info.Sig = v;
                else if (k == "missing") info.Missing = v;
            }
            if (string.IsNullOrEmpty(info.Profile)) info.Profile = "compat";
            if (string.IsNullOrEmpty(info.Sig)) info.Sig = info.Profile;
        }

        private void UpdateCpuLabel() {
            if (_cpu == null || !_cpu.Parsed) {
                _cpuTone = UiSemanticTone.Error;
                if (_lblCpuTitle != null) _lblCpuTitle.Text = "CPU 未检出";
                if (_lblCpuInfo != null) {
                    _lblCpuInfo.Text = "未能检测 CPU 能力（请确认 tools\\adapter_probe.exe 完整）";
                    _lblCpuInfo.Foreground = FreezeBrush(ColErr);
                }
                if (_lblCpuBadge != null) {
                    _lblCpuBadge.Text = "异常";
                    _lblCpuBadge.Foreground = FreezeBrush(ColErr);
                }
                RefreshHomeTelemetryStrip();
                return;
            }
            string name = string.IsNullOrEmpty(_cpu.Brand) ? _cpu.Vendor : _cpu.Brand;
            if (_lblCpuTitle != null) _lblCpuTitle.Text = name;
            if (_cpu.Ok) {
                _cpuTone = UiSemanticTone.Success;
                if (_lblCpuInfo != null) {
                    _lblCpuInfo.Text = string.Format("执行文件：{0} | 满足要求", _cpu.ProfileLabel);
                    _lblCpuInfo.Foreground = FreezeBrush(ColPlat2);
                }
                if (_lblCpuBadge != null) {
                    _lblCpuBadge.Text = string.Equals(_cpu.Profile, "native-zen2", StringComparison.OrdinalIgnoreCase) ? "Zen 2+" : "兼容版";
                    _lblCpuBadge.Foreground = FreezeBrush(ColEmeraldBright);
                }
            } else {
                _cpuTone = UiSemanticTone.Error;
                string miss = string.IsNullOrEmpty(_cpu.Missing) ? "缺少必需 CPU 指令集" : _cpu.Missing;
                if (_lblCpuInfo != null) {
                    _lblCpuInfo.Text = string.Format("不满足要求（缺少：{0}）", miss);
                    _lblCpuInfo.Foreground = FreezeBrush(ColErr);
                }
                if (_lblCpuBadge != null) {
                    _lblCpuBadge.Text = "不满足";
                    _lblCpuBadge.Foreground = FreezeBrush(ColErr);
                }
            }
            RefreshHomeTelemetryStrip();
        }

        private static void ParseAdapterLine(string payload, AdapterInfo info) {
            foreach (string part in payload.Split('|')) {
                int eq = part.IndexOf('=');
                if (eq <= 0) continue;
                string k = part.Substring(0, eq).Trim();
                string v = part.Substring(eq + 1).Trim();
                if (k == "ok") info.Ok = (v == "1");
                else if (k == "name") info.Name = v;
                else if (k == "vendor") info.VendorHex = v;
                else if (k == "device") info.DeviceHex = v;
                else if (k == "driver") info.DriverHex = v;
                else if (k == "driver_version") info.DriverVersion = v;
                else if (k == "wave") { int w; int.TryParse(v, out w); info.Wave = w; }
                else if (k == "vram_mb") { long m; long.TryParse(v, out m); info.VramMb = m; }
                else if (k == "view_heap_hr") info.ViewHeapHr = v;
                else if (k == "rebar") info.Rebar = (v == "1");
                else if (k == "missing") info.Missing = v;
            }
        }

        private void UpdateGpuLabel() {
            if (_adapter == null) return;
            if (!string.IsNullOrEmpty(_adapter.ProbeError)) {
                _gpuTone = UiSemanticTone.Error;
                if (_lblGpuTitle != null) _lblGpuTitle.Text = "显卡检测异常";
                if (_lblGpuInfo != null) {
                    _lblGpuInfo.Text = _adapter.ProbeError;
                    _lblGpuInfo.Foreground = FreezeBrush(ColErr);
                }
                if (_lblGpuBadge != null) {
                    _lblGpuBadge.Text = "异常";
                    _lblGpuBadge.Foreground = FreezeBrush(ColErr);
                }
                RefreshHomeTelemetryStrip();
                return;
            }
            string waveStr = _adapter.Wave > 0 ? ("Wave" + _adapter.Wave) : "未知Wave";
            string vramStr = _adapter.VramMb > 0 ? string.Format(CultureInfo.InvariantCulture, "{0:F1} GB 显存", _adapter.VramMb / 1024.0) : "";
            string drvStr = !string.IsNullOrEmpty(_adapter.DriverVersion) ? _adapter.DriverVersion : _adapter.DriverHex;
            if (_lblGpuTitle != null) _lblGpuTitle.Text = string.IsNullOrEmpty(_adapter.Name) ? "未知显卡" : _adapter.Name;
            if (_adapter.Ok) {
                bool warn;
                string note = FormatGpuAdvisoryNoteStatic(_adapter.IsNvidia, _adapter.VramMb, out warn);
                _gpuTone = warn ? UiSemanticTone.Warning : UiSemanticTone.Success;
                if (_lblGpuInfo != null) {
                    _lblGpuInfo.Text = string.Format("驱动 {0} · {1} · {2}{3}", drvStr, waveStr, vramStr, note);
                    _lblGpuInfo.Foreground = FreezeBrush(warn ? ColWarn : ColPlat2);
                }
                if (_lblGpuBadge != null) {
                    _lblGpuBadge.Text = warn ? "注意" : "通过";
                    _lblGpuBadge.Foreground = FreezeBrush(warn ? ColWarn : ColEmeraldBright);
                }
            } else {
                _gpuTone = UiSemanticTone.Error;
                string miss = string.IsNullOrEmpty(_adapter.Missing) ? "不支持必需的 D3D12 特性" : _adapter.Missing;
                if (_lblGpuInfo != null) {
                    _lblGpuInfo.Text = string.Format("驱动 {0} · {1} | 缺少：{2}", drvStr, waveStr, miss);
                    _lblGpuInfo.Foreground = FreezeBrush(ColErr);
                }
                if (_lblGpuBadge != null) {
                    _lblGpuBadge.Text = "不满足";
                    _lblGpuBadge.Foreground = FreezeBrush(ColErr);
                }
            }
            RefreshHomeTelemetryStrip();
        }

        internal static string FormatGpuAdvisoryNoteStatic(bool isNvidia, long vramMb, out bool warn) {
            string note = "";
            warn = false;
            if (isNvidia) {
                note += " | 注意：N 卡 Wave32 死锁着色器修复已合入但当前仍无法正常进入游戏（实机待验证，可能卡顿/花屏，修复进行中）";
                warn = true;
            }
            if (vramMb > 0 && vramMb < 11000) {
                note += " | 警告：低于最低配置（12 GB 显存），1440p 默认画质可能因显存/内存不足被终止，建议改用 1080p 或更高显存显卡";
                warn = true;
            }
            return note;
        }

        internal static string FormatRamStatusStatic(ulong totalPhysBytes, ulong availPhysBytes, out bool isBelowMin, out bool isTightWarn) {
            isBelowMin = false;
            isTightWarn = false;
            if (totalPhysBytes == 0) {
                isTightWarn = true;
                return "系统内存：未能检测（最低 16 GB，推荐 32 GB）";
            }
            double totalGb = totalPhysBytes / (1024.0 * 1024.0 * 1024.0);
            double availGb = availPhysBytes / (1024.0 * 1024.0 * 1024.0);
            if (totalGb < 15.0) {
                isBelowMin = true;
                return string.Format(CultureInfo.InvariantCulture,
                    "系统内存：{0:F1} GB（当前可用 {1:F1} GB）| 低于 16 GB 最低要求（建议 ≥ 32 GB，否则可能保护退出）",
                    totalGb, availGb);
            }
            if (totalGb < 28.0) {
                isTightWarn = true;
                return string.Format(CultureInfo.InvariantCulture,
                    "系统内存：{0:F1} GB（当前可用 {1:F1} GB）| 满足 16 GB 最低要求（推荐 32 GB；游玩前建议关闭高内存后台）",
                    totalGb, availGb);
            }
            return string.Format(CultureInfo.InvariantCulture,
                "系统内存：{0:F1} GB（当前可用 {1:F1} GB）| 满足推荐要求（≥ 32 GB）",
                totalGb, availGb);
        }

        private void ProbeRamInfo() {
            ulong totalPhys, availPhys, totalPf, availPf;
            if (NativeWin32.ProbeSystemMemory(out totalPhys, out availPhys, out totalPf, out availPf)) {
                bool belowMin, tightWarn;
                string fullStatus = FormatRamStatusStatic(totalPhys, availPhys, out belowMin, out tightWarn);
                double totalGb = totalPhys / (1024.0 * 1024.0 * 1024.0);
                double availGb = availPhys / (1024.0 * 1024.0 * 1024.0);
                if (_lblRamTitle != null) {
                    _lblRamTitle.Text = string.Format(CultureInfo.InvariantCulture, "{0:F1} GB（可用 {1:F1} GB）", totalGb, availGb);
                }
                if (_lblRamInfo != null) {
                    _lblRamInfo.Text = fullStatus;
                    _lblRamInfo.Foreground = FreezeBrush(belowMin ? ColErr : (tightWarn ? ColWarn : ColPlat2));
                }
                _ramTone = belowMin ? UiSemanticTone.Error : (tightWarn ? UiSemanticTone.Warning : UiSemanticTone.Success);
                if (_lblRamBadge != null) {
                    _lblRamBadge.Text = belowMin ? "不足" : (tightWarn ? "偏紧" : "推荐");
                    _lblRamBadge.Foreground = FreezeBrush(ToneToColor(_ramTone));
                }
                AppendLog(string.Format(CultureInfo.InvariantCulture,
                    "[RAM] total={0:F2} GiB avail={1:F2} GiB commit_total={2:F2} GiB commit_avail={3:F2} GiB",
                    totalGb,
                    availGb,
                    totalPf / (1024.0 * 1024.0 * 1024.0),
                    availPf / (1024.0 * 1024.0 * 1024.0)));
            } else {
                _ramTone = UiSemanticTone.Warning;
                if (_lblRamTitle != null) _lblRamTitle.Text = "未能检测";
                if (_lblRamInfo != null) {
                    _lblRamInfo.Text = "系统内存：未能检测（最低 16 GB，推荐 32 GB）";
                    _lblRamInfo.Foreground = FreezeBrush(ColWarn);
                }
                if (_lblRamBadge != null) {
                    _lblRamBadge.Text = "未检";
                    _lblRamBadge.Foreground = FreezeBrush(ColWarn);
                }
            }
            RefreshHomeTelemetryStrip();
        }

        internal static void ParseKbmPrefsStatic(string content, out double sensDegPerCount, out bool invertY) {
            sensDegPerCount = 0.07;
            invertY = false;
            if (string.IsNullOrEmpty(content)) return;
            foreach (string rawLine in content.Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries)) {
                string line = rawLine.Trim();
                if (line.Length == 0 || line.StartsWith("#", StringComparison.Ordinal)) continue;
                int eq = line.IndexOf('=');
                if (eq <= 0) continue;
                string k = line.Substring(0, eq).Trim().ToLowerInvariant();
                string v = line.Substring(eq + 1).Trim();
                if (k == "sens" || k == "mouse_sens") {
                    double parsed;
                    if (double.TryParse(v, NumberStyles.Float, CultureInfo.InvariantCulture, out parsed) &&
                        !double.IsNaN(parsed) && !double.IsInfinity(parsed) && parsed > 0.0) {
                        if (parsed < 0.01) parsed = 0.01;
                        if (parsed > 1.00) parsed = 1.00;
                        sensDegPerCount = Math.Round(parsed, 2);
                    }
                } else if (k == "invert_y" || k == "mouse_invert_y") {
                    invertY = string.Equals(v, "1", StringComparison.Ordinal)
                        || string.Equals(v, "true", StringComparison.OrdinalIgnoreCase)
                        || string.Equals(v, "on", StringComparison.OrdinalIgnoreCase);
                }
            }
        }

        internal static string FormatKbmPrefsStatic(double sensDegPerCount, bool invertY) {
            double clamped = sensDegPerCount;
            if (double.IsNaN(clamped) || double.IsInfinity(clamped) || clamped <= 0.0) clamped = 0.07;
            if (clamped < 0.01) clamped = 0.01;
            if (clamped > 1.00) clamped = 1.00;
            return string.Format(CultureInfo.InvariantCulture, "sens={0:F2}\ninvert_y={1}\n", clamped, invertY ? 1 : 0);
        }

        internal static void ApplyKbmLaunchEnvStatic(Action<string, string> setEnv, double sensDegPerCount, bool invertY) {
            if (setEnv == null) return;
            double clamped = sensDegPerCount;
            if (double.IsNaN(clamped) || double.IsInfinity(clamped) || clamped <= 0.0) clamped = 0.07;
            if (clamped < 0.01) clamped = 0.01;
            if (clamped > 1.00) clamped = 1.00;
            setEnv("GTA6_MOUSE_SENS", clamped.ToString("0.00", CultureInfo.InvariantCulture));
            setEnv("GTA6_MOUSE_INVERT_Y", invertY ? "1" : "0");
        }

        private static string GetUserKbmPrefsPath() {
            string localApp = GetLocalAppDataRootStatic();
            return !string.IsNullOrEmpty(localApp) ? Path.Combine(localApp, UserPrefsFolderName, "kbm_prefs.txt") : null;
        }

        private void SyncMouseSensUiFromState() {
            double v = _mouseSensDegPerCount;
            if (double.IsNaN(v) || double.IsInfinity(v) || v <= 0.0) v = 0.07;
            if (v < 0.01) v = 0.01;
            if (v > 1.00) v = 1.00;
            if (_sldMouseSens != null) _sldMouseSens.Value = v;
            if (_txtMouseSens != null) _txtMouseSens.Text = v.ToString("0.00", CultureInfo.InvariantCulture);
        }

        private void OnMouseSensSliderChanged(object sender, RoutedPropertyChangedEventArgs<double> e) {
            if (_loadingKbmPrefs || _sldMouseSens == null) return;
            double v = Math.Round(_sldMouseSens.Value, 2);
            if (v < 0.01) v = 0.01;
            if (v > 1.00) v = 1.00;
            _mouseSensDegPerCount = v;
            _loadingKbmPrefs = true;
            try {
                if (_txtMouseSens != null) _txtMouseSens.Text = v.ToString("0.00", CultureInfo.InvariantCulture);
            } finally {
                _loadingKbmPrefs = false;
            }
            SaveLauncherPrefs();
            RefreshHomeTelemetryStrip();
        }

        private void OnMouseSensTextCommitted(object sender, EventArgs e) {
            if (_loadingKbmPrefs || _txtMouseSens == null) return;
            double parsed;
            if (double.TryParse((_txtMouseSens.Text ?? "").Trim(), NumberStyles.Float, CultureInfo.InvariantCulture, out parsed) &&
                !double.IsNaN(parsed) && !double.IsInfinity(parsed) && parsed > 0.0) {
                if (parsed < 0.01) parsed = 0.01;
                if (parsed > 1.00) parsed = 1.00;
                _mouseSensDegPerCount = Math.Round(parsed, 2);
                SaveLauncherPrefs();
            }
            _loadingKbmPrefs = true;
            try {
                SyncMouseSensUiFromState();
            } finally {
                _loadingKbmPrefs = false;
            }
            RefreshHomeTelemetryStrip();
        }

        private void OnKbmPrefsUiChanged(object sender, EventArgs e) {
            if (_loadingKbmPrefs) return;
            if (_chkInvertY != null) _mouseInvertY = (_chkInvertY.IsChecked == true);
            SaveLauncherPrefs();
            RefreshHomeTelemetryStrip();
        }

        // =========================================================================
        // Display Resolution Selection + Unified Launcher Prefs + Auto-Update
        // =========================================================================

        internal const string DefaultDisplayMode = "auto";
        internal const int MinDisplayWidth = 640;
        internal const int MinDisplayHeight = 360;
        internal const int MaxDisplayWidth = 7680;
        internal const int MaxDisplayHeight = 4320;
#if GITHUB_RELEASE
        internal const string DefaultUpdateFeedUrl = "https://github.com/Native-Game-S/doomsday/releases/latest/download/latest.json";
#else
        // Public open-source edition defaults exclusively to the GitHub Releases feed.
        internal const string DefaultUpdateFeedUrl = "https://github.com/Native-Game-S/doomsday/releases/latest/download/latest.json";
#endif
        private static readonly string[] RetiredLegacyDefaultFeedUrls = new string[0];

        internal static bool IsRetiredDefaultFeedUrlStatic(string rawUrl) {
            string u = (rawUrl ?? "").Trim();
            if (u.Length == 0) return false;
            for (int i = 0; i < RetiredLegacyDefaultFeedUrls.Length; i++) {
                if (string.Equals(u, RetiredLegacyDefaultFeedUrls[i], StringComparison.OrdinalIgnoreCase)) {
                    return true;
                }
            }
            return false;
        }

        internal static readonly string[] PresetDisplayModes = new string[] {
            "auto", "1280x720", "1600x900", "1920x1080", "2560x1440", "3840x2160"
        };

        internal static bool TryParseDisplayModeStatic(string raw, out string canonical, out int width, out int height, out string error) {
            canonical = DefaultDisplayMode;
            width = 0;
            height = 0;
            error = null;
            if (string.IsNullOrWhiteSpace(raw)) {
                return true;
            }
            string s = raw.Trim().ToLowerInvariant();
            if (s == "auto" || s == "desktop" || s == "跟随桌面（自动）" || s == "跟随桌面") {
                return true;
            }
            if (s == "720p") { canonical = "1280x720"; width = 1280; height = 720; return true; }
            if (s == "900p") { canonical = "1600x900"; width = 1600; height = 900; return true; }
            if (s == "1080p") { canonical = "1920x1080"; width = 1920; height = 1080; return true; }
            if (s == "1440p") { canonical = "2560x1440"; width = 2560; height = 1440; return true; }
            if (s == "4k" || s == "2160p") { canonical = "3840x2160"; width = 3840; height = 2160; return true; }

            string norm = s.Replace('\u00D7', 'x').Replace('*', 'x').Replace(" ", "");
            string[] parts = norm.Split('x');
            if (parts.Length != 2) {
                error = "格式无效，请使用 宽x高（例如 1920x1080）";
                return false;
            }
            int w, h;
            if (!int.TryParse(parts[0], NumberStyles.None, CultureInfo.InvariantCulture, out w) ||
                !int.TryParse(parts[1], NumberStyles.None, CultureInfo.InvariantCulture, out h)) {
                error = "宽高必须为正整数（例如 1920x1080）";
                return false;
            }
            if (w < MinDisplayWidth || h < MinDisplayHeight) {
                error = string.Format(CultureInfo.InvariantCulture, "分辨率不能低于 {0}×{1}", MinDisplayWidth, MinDisplayHeight);
                return false;
            }
            if (w > MaxDisplayWidth || h > MaxDisplayHeight) {
                error = string.Format(CultureInfo.InvariantCulture, "分辨率不能超过 {0}×{1}", MaxDisplayWidth, MaxDisplayHeight);
                return false;
            }
            if ((w & 1) != 0 || (h & 1) != 0) {
                error = "宽与高均须为偶数（例如 1920x1080）";
                return false;
            }
            canonical = string.Format(CultureInfo.InvariantCulture, "{0}x{1}", w, h);
            width = w;
            height = h;
            return true;
        }

        internal static string NormalizeDisplayModeOrFallbackStatic(string raw, string fallback) {
            string fb = DefaultDisplayMode;
            string fbCanon;
            int fw, fh;
            string ferr;
            if (!string.IsNullOrWhiteSpace(fallback) && TryParseDisplayModeStatic(fallback, out fbCanon, out fw, out fh, out ferr)) {
                fb = fbCanon;
            }
            string canon;
            int w, h;
            string err;
            if (TryParseDisplayModeStatic(raw, out canon, out w, out h, out err)) {
                return canon;
            }
            return fb;
        }

        internal static string FormatDisplayModeHintStatic(string canonicalMode, int deskW, int deskH) {
            if (deskW < MinDisplayWidth || deskH < MinDisplayHeight) { deskW = 1920; deskH = 1080; }
            string canon;
            int w, h;
            string err;
            if (!TryParseDisplayModeStatic(canonicalMode, out canon, out w, out h, out err) || canon == DefaultDisplayMode) {
                return string.Format(CultureInfo.InvariantCulture,
                    "当前桌面 {0}×{1} | 自动跟随桌面 → 无边框全屏（3D 1:1 渲染，游戏内 Alt+Enter 可切换窗口/全屏）",
                    deskW, deskH);
            }
            if (w >= deskW && h >= deskH) {
                if (w == deskW && h == deskH) {
                    return string.Format(CultureInfo.InvariantCulture,
                        "当前桌面 {0}×{1} | 所选 {2}×{3} = 桌面 → 无边框全屏（桌面大小，游戏内 Alt+Enter 可切换）",
                        deskW, deskH, w, h);
                }
                return string.Format(CultureInfo.InvariantCulture,
                    "当前桌面 {0}×{1} | 所选 {2}×{3} ≥ 桌面 → 无边框全屏（桌面大小窗口，3D 按 {2}×{3} 渲染，Alt+Enter 可切换）",
                    deskW, deskH, w, h);
            }
            return string.Format(CultureInfo.InvariantCulture,
                "当前桌面 {0}×{1} | 所选 {2}×{3} < 桌面 → 窗口模式（{2}×{3}，游戏内 Alt+Enter 可切换无边框全屏）",
                deskW, deskH, w, h);
        }

        internal static void ApplyDisplayLaunchEnvStatic(Action<string, string> setEnv, string displayMode) {
            if (setEnv == null) return;
            string canon = NormalizeDisplayModeOrFallbackStatic(displayMode, DefaultDisplayMode);
            setEnv("GTA6_DISPLAY_MODE", canon);
        }

        internal sealed class LauncherPrefsData {
            public double MouseSens = 0.07;
            public bool InvertY = false;
            public string DisplayMode = DefaultDisplayMode;
            public bool AutoUpdate = true;
            public string UpdateFeed = "";
        }

        internal static LauncherPrefsData ParseLauncherPrefsStatic(string content) {
            var p = new LauncherPrefsData();
            if (string.IsNullOrEmpty(content)) return p;
            double sens;
            bool inv;
            ParseKbmPrefsStatic(content, out sens, out inv);
            p.MouseSens = sens;
            p.InvertY = inv;
            foreach (string rawLine in content.Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries)) {
                string line = rawLine.Trim();
                if (line.Length == 0 || line.StartsWith("#", StringComparison.Ordinal)) continue;
                int eq = line.IndexOf('=');
                if (eq <= 0) continue;
                string k = line.Substring(0, eq).Trim().ToLowerInvariant();
                string v = line.Substring(eq + 1).Trim();
                if (k == "display_mode" || k == "resolution") {
                    p.DisplayMode = NormalizeDisplayModeOrFallbackStatic(v, DefaultDisplayMode);
                } else if (k == "auto_update") {
                    if (string.Equals(v, "0", StringComparison.Ordinal) ||
                        string.Equals(v, "false", StringComparison.OrdinalIgnoreCase) ||
                        string.Equals(v, "off", StringComparison.OrdinalIgnoreCase)) {
                        p.AutoUpdate = false;
                    } else if (string.Equals(v, "1", StringComparison.Ordinal) ||
                        string.Equals(v, "true", StringComparison.OrdinalIgnoreCase) ||
                        string.Equals(v, "on", StringComparison.OrdinalIgnoreCase)) {
                        p.AutoUpdate = true;
                    }
                } else if (k == "update_feed") {
                    if (v.StartsWith("https://", StringComparison.OrdinalIgnoreCase) ||
                        v.StartsWith("http://", StringComparison.OrdinalIgnoreCase)) {
                        p.UpdateFeed = v;
                    }
                }
            }
            return p;
        }

        internal static string FormatLauncherPrefsStatic(LauncherPrefsData prefs) {
            if (prefs == null) prefs = new LauncherPrefsData();
            double clamped = prefs.MouseSens;
            if (double.IsNaN(clamped) || double.IsInfinity(clamped) || clamped <= 0.0) clamped = 0.07;
            if (clamped < 0.01) clamped = 0.01;
            if (clamped > 1.00) clamped = 1.00;
            string disp = NormalizeDisplayModeOrFallbackStatic(prefs.DisplayMode, DefaultDisplayMode);
            var sb = new StringBuilder();
            sb.AppendFormat(CultureInfo.InvariantCulture, "sens={0:F2}\n", clamped);
            sb.AppendFormat(CultureInfo.InvariantCulture, "invert_y={0}\n", prefs.InvertY ? 1 : 0);
            sb.AppendFormat(CultureInfo.InvariantCulture, "display_mode={0}\n", disp);
            sb.AppendFormat(CultureInfo.InvariantCulture, "auto_update={0}\n", prefs.AutoUpdate ? 1 : 0);
            if (!string.IsNullOrWhiteSpace(prefs.UpdateFeed)) {
                sb.AppendFormat(CultureInfo.InvariantCulture, "update_feed={0}\n", prefs.UpdateFeed.Trim());
            }
            return sb.ToString();
        }

        private static string GetUserLauncherPrefsPath() {
            string localApp = GetLocalAppDataRootStatic();
            return !string.IsNullOrEmpty(localApp) ? Path.Combine(localApp, UserPrefsFolderName, "launcher_prefs.txt") : null;
        }

        internal static LauncherPrefsData LoadLauncherPrefsWithMigrationStatic(
            string rootDir,
            string buildDir,
            string localAppRoot,
            out bool migratedFromLegacy,
            Action<string> logFn)
        {
            migratedFromLegacy = false;
            string text = null;
            string legacySrc = null;
            try {
                if (!string.IsNullOrEmpty(rootDir)) {
                    string rootPrefs = Path.Combine(rootDir, "launcher_prefs.txt");
                    if (File.Exists(rootPrefs)) text = File.ReadAllText(rootPrefs, Encoding.UTF8);
                }
                if (text == null && !string.IsNullOrEmpty(localAppRoot)) {
                    string userPrefs = Path.Combine(localAppRoot, UserPrefsFolderName, "launcher_prefs.txt");
                    if (File.Exists(userPrefs)) text = File.ReadAllText(userPrefs, Encoding.UTF8);
                }
                if (text == null && !string.IsNullOrEmpty(localAppRoot)) {
                    for (int i = 0; i < LegacyUserPrefsFolderNames.Length; i++) {
                        string legacyPrefs = Path.Combine(localAppRoot, LegacyUserPrefsFolderNames[i], "launcher_prefs.txt");
                        if (File.Exists(legacyPrefs)) {
                            text = File.ReadAllText(legacyPrefs, Encoding.UTF8);
                            legacySrc = legacyPrefs;
                            migratedFromLegacy = true;
                            break;
                        }
                    }
                }
                if (text == null && !string.IsNullOrEmpty(buildDir)) {
                    string oldLocal = Path.Combine(buildDir, "kbm_prefs.txt");
                    if (File.Exists(oldLocal)) text = File.ReadAllText(oldLocal, Encoding.UTF8);
                }
                if (text == null && !string.IsNullOrEmpty(localAppRoot)) {
                    string curKbm = Path.Combine(localAppRoot, UserPrefsFolderName, "kbm_prefs.txt");
                    if (File.Exists(curKbm)) text = File.ReadAllText(curKbm, Encoding.UTF8);
                }
                if (text == null && !string.IsNullOrEmpty(localAppRoot)) {
                    for (int i = 0; i < LegacyUserPrefsFolderNames.Length; i++) {
                        string legacyKbm = Path.Combine(localAppRoot, LegacyUserPrefsFolderNames[i], "kbm_prefs.txt");
                        if (File.Exists(legacyKbm)) {
                            text = File.ReadAllText(legacyKbm, Encoding.UTF8);
                            legacySrc = legacyKbm;
                            migratedFromLegacy = true;
                            break;
                        }
                    }
                }
            } catch { }

            LauncherPrefsData p = ParseLauncherPrefsStatic(text);
            if (migratedFromLegacy && IsRetiredDefaultFeedUrlStatic(p.UpdateFeed)) {
                p.UpdateFeed = "";
            }
            if (migratedFromLegacy && !string.IsNullOrEmpty(localAppRoot)) {
                try {
                    string newDir = Path.Combine(localAppRoot, UserPrefsFolderName);
                    Directory.CreateDirectory(newDir);
                    File.WriteAllText(Path.Combine(newDir, "launcher_prefs.txt"), FormatLauncherPrefsStatic(p), new UTF8Encoding(false));
                    File.WriteAllText(Path.Combine(newDir, "kbm_prefs.txt"), FormatKbmPrefsStatic(p.MouseSens, p.InvertY), new UTF8Encoding(false));
                    if (logFn != null) {
                        logFn("[PREFS] 已从旧偏好目录一次性迁移配置到 " + newDir + " (来源=" + Path.GetFileName(legacySrc ?? "") + ")");
                    }
                } catch { }
            }
            return p;
        }

        private void LoadLauncherPrefs() {
            bool migrated;
            LauncherPrefsData p = LoadLauncherPrefsWithMigrationStatic(_rootDir, _buildDir, GetLocalAppDataRootStatic(), out migrated, AppendLog);
            _mouseSensDegPerCount = p.MouseSens;
            _mouseInvertY = p.InvertY;
            _displayMode = p.DisplayMode;
            _autoUpdateEnabled = p.AutoUpdate;
            _customUpdateFeed = p.UpdateFeed ?? "";

            _loadingKbmPrefs = true;
            try {
                SyncMouseSensUiFromState();
                if (_chkInvertY != null) _chkInvertY.IsChecked = _mouseInvertY;
                if (_chkAutoUpdate != null) _chkAutoUpdate.IsChecked = _autoUpdateEnabled;
                SyncDisplayModeUiFromState();
            } finally {
                _loadingKbmPrefs = false;
            }
            RefreshHomeTelemetryStrip();
        }

        private void SyncDisplayModeUiFromState() {
            if (_cmbDisplayMode == null) return;
            int presetIdx = -1;
            for (int i = 0; i < PresetDisplayModes.Length; i++) {
                if (string.Equals(PresetDisplayModes[i], _displayMode, StringComparison.OrdinalIgnoreCase)) {
                    presetIdx = i;
                    break;
                }
            }
            if (presetIdx >= 0) {
                _cmbDisplayMode.SelectedIndex = presetIdx;
                SetCustomResVisible(false);
            } else {
                _cmbDisplayMode.SelectedIndex = PresetDisplayModes.Length; // "自定义…"
                if (_txtCustomRes != null) {
                    _txtCustomRes.Text = _displayMode;
                }
                SetCustomResVisible(true);
            }
            if (_lblDisplayHint != null) {
                _lblDisplayHint.Foreground = FreezeBrush(ColPlat3);
                _lblDisplayHint.Text = FormatDisplayModeHintStatic(_displayMode, _deskWidth, _deskHeight);
            }
        }

        private void SaveLauncherPrefs() {
            string kbmBody = FormatKbmPrefsStatic(_mouseSensDegPerCount, _mouseInvertY);
            try {
                if (!string.IsNullOrEmpty(_buildDir) && Directory.Exists(_buildDir)) {
                    File.WriteAllText(Path.Combine(_buildDir, "kbm_prefs.txt"), kbmBody, new UTF8Encoding(false));
                }
            } catch { }
            try {
                string userPath = GetUserKbmPrefsPath();
                if (!string.IsNullOrEmpty(userPath)) {
                    Directory.CreateDirectory(Path.GetDirectoryName(userPath));
                    File.WriteAllText(userPath, kbmBody, new UTF8Encoding(false));
                }
            } catch { }
            var p = new LauncherPrefsData {
                MouseSens = _mouseSensDegPerCount,
                InvertY = _mouseInvertY,
                DisplayMode = _displayMode,
                AutoUpdate = _autoUpdateEnabled,
                UpdateFeed = _customUpdateFeed
            };
            string body = FormatLauncherPrefsStatic(p);
            try {
                File.WriteAllText(Path.Combine(_rootDir, "launcher_prefs.txt"), body, new UTF8Encoding(false));
            } catch { }
            try {
                string userPrefs = GetUserLauncherPrefsPath();
                if (!string.IsNullOrEmpty(userPrefs)) {
                    Directory.CreateDirectory(Path.GetDirectoryName(userPrefs));
                    File.WriteAllText(userPrefs, body, new UTF8Encoding(false));
                }
            } catch { }
        }

        private void OnDisplayModeComboChanged(object sender, EventArgs e) {
            if (_loadingKbmPrefs || _cmbDisplayMode == null) return;
            int idx = _cmbDisplayMode.SelectedIndex;
            if (idx >= 0 && idx < PresetDisplayModes.Length) {
                _displayMode = PresetDisplayModes[idx];
                SetCustomResVisible(false);
                if (_lblDisplayHint != null) {
                    _lblDisplayHint.Foreground = FreezeBrush(ColPlat3);
                    _lblDisplayHint.Text = FormatDisplayModeHintStatic(_displayMode, _deskWidth, _deskHeight);
                }
                SaveLauncherPrefs();
                RefreshHomeTelemetryStrip();
            } else {
                SetCustomResVisible(true);
                if (_txtCustomRes != null) {
                    if (string.IsNullOrWhiteSpace(_txtCustomRes.Text) || string.Equals(_displayMode, DefaultDisplayMode, StringComparison.OrdinalIgnoreCase)) {
                        _txtCustomRes.Text = _deskWidth + "x" + _deskHeight;
                    } else {
                        _txtCustomRes.Text = _displayMode;
                    }
                    _txtCustomRes.Focus();
                    _txtCustomRes.SelectAll();
                }
                if (_lblDisplayHint != null) {
                    _lblDisplayHint.Foreground = FreezeBrush(ColPlat3);
                    _lblDisplayHint.Text = "请输入 宽x高（偶数，640×360 ~ 7680×4320）后点击“应用”；当前生效：" + _displayMode;
                }
            }
        }

        private void OnApplyCustomResClicked(object sender, EventArgs e) {
            if (_txtCustomRes == null) return;
            string raw = (_txtCustomRes.Text ?? "").Trim();
            string canon;
            int w, h;
            string err;
            if (!TryParseDisplayModeStatic(raw, out canon, out w, out h, out err)) {
                if (_lblDisplayHint != null) {
                    _lblDisplayHint.Foreground = FreezeBrush(ColErr);
                    _lblDisplayHint.Text = string.Format("自定义分辨率无效（{0}），已保持为：{1}", err, _displayMode);
                }
                _txtCustomRes.Text = string.Equals(_displayMode, DefaultDisplayMode, StringComparison.OrdinalIgnoreCase)
                    ? (_deskWidth + "x" + _deskHeight) : _displayMode;
                return;
            }
            _displayMode = canon;
            _loadingKbmPrefs = true;
            try {
                SyncDisplayModeUiFromState();
            } finally {
                _loadingKbmPrefs = false;
            }
            SaveLauncherPrefs();
            RefreshHomeTelemetryStrip();
        }

        private void OnAutoUpdateCheckedChanged(object sender, EventArgs e) {
            if (_loadingKbmPrefs || _chkAutoUpdate == null) return;
            _autoUpdateEnabled = (_chkAutoUpdate.IsChecked == true);
            SaveLauncherPrefs();
            AppendLog("[UPDATE] 自动更新开关变更: auto_update=" + (_autoUpdateEnabled ? "1" : "0"));
        }

        internal enum UpdateCompareResult {
            Invalid = 0,
            DevSkip = 1,
            UpToDate = 2,
            OlderThanLocal = 3,
            UpdateAvailable = 4
        }

        internal sealed class UpdateManifest {
            public int Schema;
            public string Channel = "main";
            public int Seq;
            public string Version = "";
            public long CommitTs;
            public string Published = "";
            public string FileName = "";
            public string Url = "";
            public string Sha256 = "";
            public long Size;
            public string Notes = "";
        }

        private sealed class MiniJsonReader {
            private readonly string _s;
            private int _i;

            public MiniJsonReader(string s) {
                _s = s ?? "";
                _i = 0;
            }

            private void SkipWs() {
                while (_i < _s.Length) {
                    char c = _s[_i];
                    if (c == ' ' || c == '\t' || c == '\r' || c == '\n') _i++;
                    else break;
                }
            }

            public bool TryParseRootObject(out Dictionary<string, object> obj, out string error) {
                obj = null;
                error = null;
                SkipWs();
                if (_i >= _s.Length || _s[_i] != '{') {
                    error = "清单 JSON 必须以对象 '{' 开头";
                    return false;
                }
                if (!TryParseObject(out obj, out error)) return false;
                SkipWs();
                if (_i != _s.Length) {
                    error = "清单 JSON 末尾存在多余内容";
                    return false;
                }
                return true;
            }

            private bool TryParseObject(out Dictionary<string, object> dict, out string error) {
                dict = new Dictionary<string, object>(StringComparer.OrdinalIgnoreCase);
                error = null;
                _i++; // '{'
                SkipWs();
                if (_i < _s.Length && _s[_i] == '}') { _i++; return true; }
                while (true) {
                    SkipWs();
                    string key;
                    if (!TryParseString(out key, out error)) return false;
                    SkipWs();
                    if (_i >= _s.Length || _s[_i] != ':') { error = "JSON 缺少冒号"; return false; }
                    _i++;
                    SkipWs();
                    object val;
                    if (!TryParseValue(out val, out error)) return false;
                    dict[key] = val;
                    SkipWs();
                    if (_i >= _s.Length) { error = "JSON 对象未闭合"; return false; }
                    if (_s[_i] == ',') { _i++; continue; }
                    if (_s[_i] == '}') { _i++; return true; }
                    error = "JSON 对象分隔符非法";
                    return false;
                }
            }

            private bool TryParseArray(out List<object> arr, out string error) {
                arr = new List<object>();
                error = null;
                _i++; // '['
                SkipWs();
                if (_i < _s.Length && _s[_i] == ']') { _i++; return true; }
                while (true) {
                    SkipWs();
                    object val;
                    if (!TryParseValue(out val, out error)) return false;
                    arr.Add(val);
                    SkipWs();
                    if (_i >= _s.Length) { error = "JSON 数组未闭合"; return false; }
                    if (_s[_i] == ',') { _i++; continue; }
                    if (_s[_i] == ']') { _i++; return true; }
                    error = "JSON 数组分隔符非法";
                    return false;
                }
            }

            private bool TryParseValue(out object val, out string error) {
                val = null;
                error = null;
                SkipWs();
                if (_i >= _s.Length) { error = "JSON 意外结束"; return false; }
                char c = _s[_i];
                if (c == '"') {
                    string str;
                    if (!TryParseString(out str, out error)) return false;
                    val = str;
                    return true;
                }
                if (c == '{') {
                    Dictionary<string, object> sub;
                    if (!TryParseObject(out sub, out error)) return false;
                    val = sub;
                    return true;
                }
                if (c == '[') {
                    List<object> list;
                    if (!TryParseArray(out list, out error)) return false;
                    val = list;
                    return true;
                }
                if (c == 't' && _s.Length - _i >= 4 && _s.Substring(_i, 4) == "true") { _i += 4; val = true; return true; }
                if (c == 'f' && _s.Length - _i >= 5 && _s.Substring(_i, 5) == "false") { _i += 5; val = false; return true; }
                if (c == 'n' && _s.Length - _i >= 4 && _s.Substring(_i, 4) == "null") { _i += 4; val = null; return true; }
                if (c == '-' || (c >= '0' && c <= '9')) {
                    int start = _i;
                    if (_s[_i] == '-') _i++;
                    int digits = 0;
                    while (_i < _s.Length && _s[_i] >= '0' && _s[_i] <= '9') { _i++; digits++; }
                    if (digits == 0) { error = "JSON 数字格式无效"; return false; }
                    bool isFloat = false;
                    if (_i < _s.Length && _s[_i] == '.') {
                        isFloat = true;
                        _i++;
                        int frac = 0;
                        while (_i < _s.Length && _s[_i] >= '0' && _s[_i] <= '9') { _i++; frac++; }
                        if (frac == 0) { error = "JSON 小数格式无效"; return false; }
                    }
                    if (_i < _s.Length && (_s[_i] == 'e' || _s[_i] == 'E')) {
                        isFloat = true;
                        _i++;
                        if (_i < _s.Length && (_s[_i] == '+' || _s[_i] == '-')) _i++;
                        int exp = 0;
                        while (_i < _s.Length && _s[_i] >= '0' && _s[_i] <= '9') { _i++; exp++; }
                        if (exp == 0) { error = "JSON 指数格式无效"; return false; }
                    }
                    string numStr = _s.Substring(start, _i - start);
                    if (!isFloat) {
                        long lv;
                        if (long.TryParse(numStr, NumberStyles.Integer, CultureInfo.InvariantCulture, out lv)) {
                            val = lv;
                            return true;
                        }
                    }
                    double dv;
                    if (double.TryParse(numStr, NumberStyles.Float, CultureInfo.InvariantCulture, out dv)) {
                        val = dv;
                        return true;
                    }
                    error = "JSON 数值溢出或无效";
                    return false;
                }
                error = "JSON 遇到意外字符 '" + c + "'";
                return false;
            }

            private bool TryParseString(out string str, out string error) {
                str = null;
                error = null;
                if (_i >= _s.Length || _s[_i] != '"') { error = "JSON 期望字符串"; return false; }
                _i++;
                var sb = new StringBuilder();
                while (_i < _s.Length) {
                    char c = _s[_i++];
                    if (c == '"') { str = sb.ToString(); return true; }
                    if (c < 0x20) { error = "JSON 字符串含未转义控制字符"; return false; }
                    if (c == '\\') {
                        if (_i >= _s.Length) { error = "JSON 转义未闭合"; return false; }
                        char esc = _s[_i++];
                        switch (esc) {
                            case '"': sb.Append('"'); break;
                            case '\\': sb.Append('\\'); break;
                            case '/': sb.Append('/'); break;
                            case 'b': sb.Append('\b'); break;
                            case 'f': sb.Append('\f'); break;
                            case 'n': sb.Append('\n'); break;
                            case 'r': sb.Append('\r'); break;
                            case 't': sb.Append('\t'); break;
                            case 'u':
                                if (_s.Length - _i < 4) { error = "JSON \\u 转义长度不足"; return false; }
                                ushort code;
                                if (!ushort.TryParse(_s.Substring(_i, 4), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out code)) {
                                    error = "JSON \\u 转义非十六进制";
                                    return false;
                                }
                                _i += 4;
                                sb.Append((char)code);
                                break;
                            default:
                                error = "JSON 未知转义字符";
                                return false;
                        }
                    } else {
                        sb.Append(c);
                    }
                }
                error = "JSON 字符串未闭合";
                return false;
            }
        }

        internal static bool IsValidHexSha256Static(string s) {
            if (string.IsNullOrEmpty(s) || s.Length != 64) return false;
            for (int i = 0; i < 64; i++) {
                char c = s[i];
                bool ok = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
                if (!ok) return false;
            }
            return true;
        }

        internal static bool TryParseUpdateManifestJsonStatic(string json, out UpdateManifest manifest, out string error) {
            manifest = null;
            error = null;
            if (string.IsNullOrWhiteSpace(json)) {
                error = "清单内容为空";
                return false;
            }
            string clean = json;
            if (clean.Length > 0 && clean[0] == '\uFEFF') clean = clean.Substring(1);

            Dictionary<string, object> root;
            var reader = new MiniJsonReader(clean);
            if (!reader.TryParseRootObject(out root, out error)) {
                return false;
            }

            object oVer, oSeq, oUrl, oSha, oSize;
            if (!root.TryGetValue("version", out oVer) || !(oVer is string) || string.IsNullOrWhiteSpace((string)oVer)) {
                error = "清单缺少有效 version 字段";
                return false;
            }
            if (!root.TryGetValue("seq", out oSeq) || !(oSeq is long) || (long)oSeq <= 0 || (long)oSeq > int.MaxValue) {
                error = "清单缺少有效正整数 seq 字段";
                return false;
            }
            if (!root.TryGetValue("url", out oUrl) || !(oUrl is string)) {
                error = "清单缺少有效 url 字段";
                return false;
            }
            string urlStr = ((string)oUrl).Trim();
            if (!urlStr.StartsWith("https://", StringComparison.OrdinalIgnoreCase) &&
                !urlStr.StartsWith("http://", StringComparison.OrdinalIgnoreCase)) {
                error = "清单 url 必须以 https:// 或 http:// 开头";
                return false;
            }
            if (!root.TryGetValue("sha256", out oSha) || !(oSha is string) || !IsValidHexSha256Static(((string)oSha).Trim())) {
                error = "清单缺少有效 64 位 SHA-256 字段";
                return false;
            }
            if (!root.TryGetValue("size", out oSize) || !(oSize is long) || (long)oSize <= 0 || (long)oSize > 512L * 1024L * 1024L) {
                error = "清单缺少有效 size 字段（须在 1B..512MB 内）";
                return false;
            }

            var m = new UpdateManifest();
            m.Version = ((string)oVer).Trim();
            m.Seq = (int)(long)oSeq;
            m.Url = urlStr;
            m.Sha256 = ((string)oSha).Trim().ToUpperInvariant();
            m.Size = (long)oSize;

            object opt;
            if (root.TryGetValue("schema", out opt) && opt is long) m.Schema = (int)(long)opt;
            if (root.TryGetValue("channel", out opt) && opt is string) m.Channel = ((string)opt).Trim();
            if (root.TryGetValue("commit_ts", out opt) && opt is long) m.CommitTs = (long)opt;
            if (root.TryGetValue("published", out opt) && opt is string) m.Published = ((string)opt).Trim();
            if (root.TryGetValue("filename", out opt) && opt is string) m.FileName = ((string)opt).Trim();
            if (root.TryGetValue("notes", out opt) && opt is string) m.Notes = ((string)opt).Trim();

            if (!string.IsNullOrEmpty(m.Published)) {
                DateTimeOffset dto;
                if (!DateTimeOffset.TryParse(m.Published, CultureInfo.InvariantCulture, DateTimeStyles.RoundtripKind, out dto)) {
                    error = "清单 published 字段不是有效 ISO 时间";
                    return false;
                }
            }
            manifest = m;
            return true;
        }

        internal static int ReadLocalBuildSeqStatic(string rootDir, string expectedVersion) {
            try {
                if (string.IsNullOrEmpty(rootDir)) return 0;
                string metaPath = Path.Combine(rootDir, "scripts", "build_meta.txt");
                if (!File.Exists(metaPath)) return 0;
                int seq = 0;
                string metaVer = null;
                foreach (string rawLine in File.ReadAllLines(metaPath, Encoding.UTF8)) {
                    string line = rawLine.Trim();
                    if (line.Length == 0 || line.StartsWith("#", StringComparison.Ordinal)) continue;
                    int eq = line.IndexOf('=');
                    if (eq <= 0) continue;
                    string k = line.Substring(0, eq).Trim().ToLowerInvariant();
                    string v = line.Substring(eq + 1).Trim();
                    if (k == "seq") {
                        int parsed;
                        if (int.TryParse(v, NumberStyles.None, CultureInfo.InvariantCulture, out parsed) && parsed > 0) {
                            seq = parsed;
                        }
                    } else if (k == "version") {
                        metaVer = v;
                    }
                }
                if (seq > 0 && (string.IsNullOrEmpty(metaVer) || string.IsNullOrEmpty(expectedVersion) ||
                    string.Equals(metaVer, expectedVersion.Trim(), StringComparison.OrdinalIgnoreCase))) {
                    return seq;
                }
            } catch { }
            return 0;
        }

        internal static string ResolveUpdateFeedUrlStatic(string cliOverride, string envOverride, string prefOverride) {
            if (!string.IsNullOrWhiteSpace(cliOverride)) return cliOverride.Trim();
            if (!string.IsNullOrWhiteSpace(envOverride)) return envOverride.Trim();
            if (!string.IsNullOrWhiteSpace(prefOverride)) return prefOverride.Trim();
            return DefaultUpdateFeedUrl;
        }

        internal static bool TryParseSemVer3Static(string raw, out int major, out int minor, out int patch) {
            major = 0; minor = 0; patch = 0;
            if (string.IsNullOrWhiteSpace(raw)) return false;
            string s = raw.Trim();
            if (s.StartsWith("v", StringComparison.OrdinalIgnoreCase)) s = s.Substring(1);
            string[] parts = s.Split('.');
            if (parts.Length != 3) return false;
            return int.TryParse(parts[0], NumberStyles.None, CultureInfo.InvariantCulture, out major)
                && int.TryParse(parts[1], NumberStyles.None, CultureInfo.InvariantCulture, out minor)
                && int.TryParse(parts[2], NumberStyles.None, CultureInfo.InvariantCulture, out patch);
        }

        internal static UpdateCompareResult CompareUpdateVersionStatic(string localVersion, int localSeq, UpdateManifest remote, out string reason) {
            reason = "";
            if (remote == null || string.IsNullOrWhiteSpace(remote.Version) || remote.Seq <= 0) {
                reason = "远端清单版本信息无效";
                return UpdateCompareResult.Invalid;
            }
            string loc = string.IsNullOrWhiteSpace(localVersion) ? "dev" : localVersion.Trim();
            if (string.Equals(loc, remote.Version, StringComparison.OrdinalIgnoreCase)) {
                reason = "版本号一致";
                return UpdateCompareResult.UpToDate;
            }
            if (localSeq > 0) {
                if (remote.Seq > localSeq) {
                    reason = string.Format(CultureInfo.InvariantCulture, "seq {0} -> {1}", localSeq, remote.Seq);
                    return UpdateCompareResult.UpdateAvailable;
                }
                if (remote.Seq == localSeq) {
                    reason = string.Format(CultureInfo.InvariantCulture, "seq 相同 ({0})", localSeq);
                    return UpdateCompareResult.UpToDate;
                }
                reason = string.Format(CultureInfo.InvariantCulture, "远端 seq ({0}) 低于本地 ({1})，不回退", remote.Seq, localSeq);
                return UpdateCompareResult.OlderThanLocal;
            }
            if (string.Equals(loc, "dev", StringComparison.OrdinalIgnoreCase)) {
                reason = "开发版本无 build_meta，跳过自动更新";
                return UpdateCompareResult.DevSkip;
            }
            int lmaj, lmin, lpat, rmaj, rmin, rpat;
            if (TryParseSemVer3Static(loc, out lmaj, out lmin, out lpat) &&
                TryParseSemVer3Static(remote.Version, out rmaj, out rmin, out rpat)) {
                int cmp = lmaj != rmaj ? lmaj.CompareTo(rmaj)
                    : (lmin != rmin ? lmin.CompareTo(rmin) : lpat.CompareTo(rpat));
                if (cmp < 0) {
                    reason = string.Format(CultureInfo.InvariantCulture, "语义版本 {0} -> {1}", loc, remote.Version);
                    return UpdateCompareResult.UpdateAvailable;
                }
                if (cmp == 0) {
                    reason = "版本号一致";
                    return UpdateCompareResult.UpToDate;
                }
                reason = string.Format(CultureInfo.InvariantCulture, "远端版本 ({0}) 低于本地 ({1})，不回退", remote.Version, loc);
                return UpdateCompareResult.OlderThanLocal;
            }
            reason = string.Format(CultureInfo.InvariantCulture, "旧版无 seq（{0} -> {1}, seq={2}）", loc, remote.Version, remote.Seq);
            return UpdateCompareResult.UpdateAvailable;
        }

        private static void EnsureTlsConfigured() {
            try {
                ServicePointManager.SecurityProtocol |= SecurityProtocolType.Tls12;
                try { ServicePointManager.SecurityProtocol |= (SecurityProtocolType)12288; } catch { }
            } catch { }
        }

        internal static bool FetchManifestJsonStatic(string feedUrl, int connectTimeoutMs, int totalTimeoutMs, out string body, out string error) {
            body = null;
            error = null;
            if (string.IsNullOrWhiteSpace(feedUrl)) {
                error = "更新源 URL 为空";
                return false;
            }
            EnsureTlsConfigured();
            string reqUrl = feedUrl;
            try {
                string sep = reqUrl.Contains("?") ? "&" : "?";
                reqUrl = reqUrl + sep + "t=" + DateTimeOffset.UtcNow.ToUnixTimeSeconds().ToString(CultureInfo.InvariantCulture);
            } catch { }

            HttpWebRequest req = null;
            System.Threading.Timer deadlineTimer = null;
            bool timedOut = false;
            try {
                req = (HttpWebRequest)WebRequest.Create(reqUrl);
                req.Method = "GET";
                req.UserAgent = "doomsdayLauncher/1.0";
                req.Timeout = Math.Max(500, connectTimeoutMs);
                req.ReadWriteTimeout = Math.Max(1000, totalTimeoutMs);
                req.CachePolicy = new HttpRequestCachePolicy(HttpRequestCacheLevel.NoCacheNoStore);
                req.Headers["Cache-Control"] = "no-cache";
                req.AllowAutoRedirect = true;

                deadlineTimer = new System.Threading.Timer(delegate {
                    timedOut = true;
                    try { if (req != null) req.Abort(); } catch { }
                }, null, Math.Max(1000, totalTimeoutMs), Timeout.Infinite);

                using (var resp = (HttpWebResponse)req.GetResponse()) {
                    if (resp.StatusCode != HttpStatusCode.OK) {
                        error = "HTTP " + ((int)resp.StatusCode).ToString(CultureInfo.InvariantCulture);
                        return false;
                    }
                    using (var st = resp.GetResponseStream())
                    using (var ms = new MemoryStream()) {
                        byte[] buf = new byte[8192];
                        int n;
                        long total = 0;
                        while (st != null && (n = st.Read(buf, 0, buf.Length)) > 0) {
                            total += n;
                            if (total > 1024 * 1024) {
                                error = "清单文件超过 1 MB 上限";
                                return false;
                            }
                            ms.Write(buf, 0, n);
                        }
                        body = Encoding.UTF8.GetString(ms.ToArray());
                        return true;
                    }
                }
            } catch (WebException wex) {
                if (timedOut || wex.Status == WebExceptionStatus.Timeout) {
                    error = "连接或请求超时";
                } else if (wex.Response is HttpWebResponse) {
                    var hresp = (HttpWebResponse)wex.Response;
                    error = "HTTP " + ((int)hresp.StatusCode).ToString(CultureInfo.InvariantCulture);
                } else {
                    error = wex.Message;
                }
                return false;
            } catch (Exception ex) {
                error = timedOut ? "请求超时" : ex.Message;
                return false;
            } finally {
                if (deadlineTimer != null) {
                    try { deadlineTimer.Dispose(); } catch { }
                }
            }
        }

        internal static bool DownloadAndVerifyPackageStatic(
            string url,
            string partPath,
            long expectedSize,
            string expectedSha256,
            int connectTimeoutMs,
            int readTimeoutMs,
            Action<int, long, long> onProgress,
            Func<bool> isCancelled,
            Action<string> logFn,
            out string error)
        {
            error = null;
            EnsureTlsConfigured();
            try {
                Directory.CreateDirectory(Path.GetDirectoryName(partPath));
                if (File.Exists(partPath)) File.Delete(partPath);

                var req = (HttpWebRequest)WebRequest.Create(url);
                req.Method = "GET";
                req.UserAgent = "doomsdayLauncher/1.0";
                req.Timeout = Math.Max(1000, connectTimeoutMs);
                req.ReadWriteTimeout = Math.Max(2000, readTimeoutMs);
                req.CachePolicy = new HttpRequestCachePolicy(HttpRequestCacheLevel.NoCacheNoStore);

                using (var resp = (HttpWebResponse)req.GetResponse()) {
                    if (resp.StatusCode != HttpStatusCode.OK) {
                        error = "下载返回 HTTP " + ((int)resp.StatusCode).ToString(CultureInfo.InvariantCulture);
                        return false;
                    }
                    long totalBytes = resp.ContentLength > 0 ? resp.ContentLength : expectedSize;
                    if (expectedSize > 0 && resp.ContentLength > 0 && resp.ContentLength != expectedSize) {
                        error = string.Format(CultureInfo.InvariantCulture, "下载文件大小不符（服务器={0}, 清单={1}）", resp.ContentLength, expectedSize);
                        return false;
                    }
                    long got = 0;
                    int lastPct = -1;
                    using (var sha = SHA256.Create())
                    using (var src = resp.GetResponseStream())
                    using (var dst = new FileStream(partPath, FileMode.Create, FileAccess.Write, FileShare.None, 65536)) {
                        byte[] buf = new byte[65536];
                        int n;
                        while (src != null && (n = src.Read(buf, 0, buf.Length)) > 0) {
                            if (isCancelled != null && isCancelled()) {
                                error = "用户取消下载";
                                return false;
                            }
                            got += n;
                            if (expectedSize > 0 && got > expectedSize) {
                                error = "下载字节数超过清单声明大小";
                                return false;
                            }
                            dst.Write(buf, 0, n);
                            sha.TransformBlock(buf, 0, n, null, 0);
                            if (onProgress != null && totalBytes > 0) {
                                int pct = (int)Math.Min(100L, (got * 100L) / totalBytes);
                                if (pct != lastPct) {
                                    lastPct = pct;
                                    onProgress(pct, got, totalBytes);
                                }
                            }
                        }
                        sha.TransformFinalBlock(new byte[0], 0, 0);
                        string actualSha = BitConverter.ToString(sha.Hash).Replace("-", "").ToUpperInvariant();
                        if (expectedSize > 0 && got != expectedSize) {
                            error = string.Format(CultureInfo.InvariantCulture, "校验失败：文件不完整（{0}/{1} B）", got, expectedSize);
                            return false;
                        }
                        if (!string.Equals(actualSha, (expectedSha256 ?? "").Trim(), StringComparison.OrdinalIgnoreCase)) {
                            error = string.Format(CultureInfo.InvariantCulture, "校验失败：SHA-256 不匹配（实际 {0}）", actualSha.Substring(0, Math.Min(12, actualSha.Length)));
                            return false;
                        }
                        if (logFn != null) {
                            logFn(string.Format(CultureInfo.InvariantCulture, "[UPDATE] DOWNLOAD_VERIFIED bytes={0} sha256={1}", got, actualSha));
                        }
                        return true;
                    }
                }
            } catch (Exception ex) {
                error = "下载失败：" + ex.Message;
                return false;
            } finally {
                if (error != null) {
                    try { if (File.Exists(partPath)) File.Delete(partPath); } catch { }
                }
            }
        }

        private static readonly string[] RequiredPackageFiles = new string[] {
            "doomsday启动器.exe",
            "version.txt",
            "使用教程.txt",
            "assets/doomsday_native.dll",
            "assets/doomsday_platform.dll",
            "d3d12/D3D12Core.dll",
            "scripts/inputs.csv",
            "scripts/gfx_pso_manifest.tsv.gz",
            "tools/adapter_probe.exe",
            "tools/pe_relinker.exe",
            "tools/pso_prewarm.exe",
            "tools/shader_compiler.exe",
            "tools/rpf9_cooker.exe",
            "tools/bink_cooker.exe",
            "tools/xm_c.dll",
            "tools/dxil.dll"
        };

        private static readonly string[] ForbiddenUpdateExts = new string[] {
            ".rpf", ".ttpf", ".g6rg", ".mp4", ".pak", ".bin", ".dmp"
        };

        internal static bool IsSafeUpdateRelativePathStatic(string rawEntryName, out string normalizedRel, out string error) {
            normalizedRel = null;
            error = null;
            if (string.IsNullOrWhiteSpace(rawEntryName)) {
                error = "ZIP 条目路径为空";
                return false;
            }
            if (rawEntryName.StartsWith("/", StringComparison.Ordinal) ||
                rawEntryName.StartsWith("\\", StringComparison.Ordinal) ||
                rawEntryName.IndexOf(':') >= 0) {
                error = "ZIP 条目包含绝对路径或盘符: " + rawEntryName;
                return false;
            }
            string[] segs = rawEntryName.Split(new[] { '/', '\\' }, StringSplitOptions.None);
            var clean = new List<string>();
            for (int i = 0; i < segs.Length; i++) {
                string seg = segs[i];
                if (seg.Length == 0) {
                    if (i == segs.Length - 1) continue; // trailing slash = directory entry
                    error = "ZIP 条目含非法空路径段: " + rawEntryName;
                    return false;
                }
                if (seg == "." || seg == "..") {
                    error = "ZIP 条目存在路径穿越（zip-slip）: " + rawEntryName;
                    return false;
                }
                clean.Add(seg);
            }
            if (clean.Count == 0) {
                error = "ZIP 条目路径无效: " + rawEntryName;
                return false;
            }
            normalizedRel = string.Join("/", clean.ToArray());
            return true;
        }

        internal static bool IsAllowedPackageMemberStatic(string normalizedRel) {
            if (string.Equals(normalizedRel, "doomsday启动器.exe", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(normalizedRel, "version.txt", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(normalizedRel, "使用教程.txt", StringComparison.OrdinalIgnoreCase)) {
                return true;
            }
            if (normalizedRel.StartsWith("tools/", StringComparison.OrdinalIgnoreCase) ||
                normalizedRel.StartsWith("scripts/", StringComparison.OrdinalIgnoreCase) ||
                normalizedRel.StartsWith("assets/", StringComparison.OrdinalIgnoreCase) ||
                normalizedRel.StartsWith("d3d12/", StringComparison.OrdinalIgnoreCase)) {
                string ext = Path.GetExtension(normalizedRel).ToLowerInvariant();
                for (int i = 0; i < ForbiddenUpdateExts.Length; i++) {
                    if (ext == ForbiddenUpdateExts[i]) return false;
                }
                return true;
            }
            return false;
        }

        internal static bool ValidateStagedPackageShapeStatic(string stagingDir, string expectedVersion, out string error) {
            error = null;
            if (string.IsNullOrEmpty(stagingDir) || !Directory.Exists(stagingDir)) {
                error = "暂存目录不存在";
                return false;
            }
            for (int i = 0; i < RequiredPackageFiles.Length; i++) {
                string full = Path.Combine(stagingDir, RequiredPackageFiles[i].Replace('/', Path.DirectorySeparatorChar));
                if (!File.Exists(full) || new FileInfo(full).Length <= 0) {
                    error = "包结构不完整，缺少必要文件: " + RequiredPackageFiles[i];
                    return false;
                }
            }
            if (!string.IsNullOrWhiteSpace(expectedVersion)) {
                string stagedVer = File.ReadAllText(Path.Combine(stagingDir, "version.txt"), Encoding.UTF8).Trim();
                if (!string.Equals(stagedVer, expectedVersion.Trim(), StringComparison.OrdinalIgnoreCase)) {
                    error = string.Format(CultureInfo.InvariantCulture, "包内 version.txt ({0}) 与清单 ({1}) 不一致", stagedVer, expectedVersion);
                    return false;
                }
            }
            return true;
        }

        internal static bool ExtractAndValidatePackageStatic(string zipPath, string stagingDir, string expectedVersion, out string error) {
            error = null;
            try {
                if (Directory.Exists(stagingDir)) Directory.Delete(stagingDir, true);
                Directory.CreateDirectory(stagingDir);
                string stagingFull = Path.GetFullPath(stagingDir).TrimEnd('\\', '/') + "\\";

                using (var arch = ZipFile.OpenRead(zipPath)) {
                    // Pass 1: inspect ALL entries before extracting a single byte
                    foreach (var entry in arch.Entries) {
                        string normRel;
                        if (!IsSafeUpdateRelativePathStatic(entry.FullName, out normRel, out error)) {
                            return false;
                        }
                        bool isDir = entry.FullName.EndsWith("/", StringComparison.Ordinal) || entry.FullName.EndsWith("\\", StringComparison.Ordinal);
                        if (isDir) continue;
                        if (!IsAllowedPackageMemberStatic(normRel)) {
                            error = "包内包含不允许的条目或路径: " + normRel;
                            return false;
                        }
                        string dest = Path.GetFullPath(Path.Combine(stagingDir, normRel.Replace('/', Path.DirectorySeparatorChar)));
                        if (!dest.StartsWith(stagingFull, StringComparison.OrdinalIgnoreCase)) {
                            error = "ZIP 条目目标越界（zip-slip）: " + entry.FullName;
                            return false;
                        }
                    }
                    // Pass 2: extract validated entries
                    foreach (var entry in arch.Entries) {
                        bool isDir = entry.FullName.EndsWith("/", StringComparison.Ordinal) || entry.FullName.EndsWith("\\", StringComparison.Ordinal);
                        if (isDir) continue;
                        string normRel;
                        IsSafeUpdateRelativePathStatic(entry.FullName, out normRel, out error);
                        string dest = Path.GetFullPath(Path.Combine(stagingDir, normRel.Replace('/', Path.DirectorySeparatorChar)));
                        Directory.CreateDirectory(Path.GetDirectoryName(dest));
                        entry.ExtractToFile(dest, true);
                    }
                }

                if (!ValidateStagedPackageShapeStatic(stagingDir, expectedVersion, out error)) {
                    return false;
                }
                return true;
            } catch (Exception ex) {
                error = "解包或校验失败：" + ex.Message;
                return false;
            } finally {
                if (error != null) {
                    try { if (Directory.Exists(stagingDir)) Directory.Delete(stagingDir, true); } catch { }
                }
            }
        }

        private static string SanitizeTagStatic(string s) {
            if (string.IsNullOrWhiteSpace(s)) return "unknown";
            var sb = new StringBuilder();
            foreach (char c in s.Trim()) {
                if ((c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '-' || c == '_') {
                    sb.Append(c);
                }
            }
            return sb.Length > 0 ? sb.ToString() : "unknown";
        }

        internal static bool ApplyStagedUpdateStatic(
            string rootDir,
            string stagingDir,
            string oldVersion,
            string newVersion,
            bool isBusy,
            Action<string> logFn,
            out string backupDir,
            out string error,
            Action<string> testFaultAfterFileRel)
        {
            backupDir = null;
            error = null;
            if (isBusy) {
                error = "转译进行中或游戏运行中，暂不应用更新（待空闲或下次启动后再应用）";
                if (logFn != null) logFn("[UPDATE] APPLY_BLOCKED_BUSY");
                return false;
            }
            if (!ValidateStagedPackageShapeStatic(stagingDir, newVersion, out error)) {
                return false;
            }

            string rootFull = Path.GetFullPath(rootDir).TrimEnd('\\', '/');
            string stageFull = Path.GetFullPath(stagingDir).TrimEnd('\\', '/');

            // Gather relative paths; replace non-EXE files first, doomsday启动器.exe second-to-last, version.txt last.
            var relFiles = new List<string>();
            foreach (string f in Directory.GetFiles(stageFull, "*", SearchOption.AllDirectories)) {
                string rel = f.Substring(stageFull.Length + 1).Replace('\\', '/');
                if (!IsAllowedPackageMemberStatic(rel)) {
                    error = "暂存目录包含不允许替换的文件: " + rel;
                    return false;
                }
                relFiles.Add(rel);
            }
            relFiles.Sort(delegate(string a, string b) {
                int pa = string.Equals(a, "version.txt", StringComparison.OrdinalIgnoreCase) ? 2
                    : (string.Equals(a, "doomsday启动器.exe", StringComparison.OrdinalIgnoreCase) ? 1 : 0);
                int pb = string.Equals(b, "version.txt", StringComparison.OrdinalIgnoreCase) ? 2
                    : (string.Equals(b, "doomsday启动器.exe", StringComparison.OrdinalIgnoreCase) ? 1 : 0);
                if (pa != pb) return pa.CompareTo(pb);
                return StringComparer.OrdinalIgnoreCase.Compare(a, b);
            });

            string updDir = Path.Combine(rootFull, "update");
            Directory.CreateDirectory(updDir);
            string bakName = "backup_" + SanitizeTagStatic(oldVersion) + "_" + DateTime.UtcNow.ToString("yyyyMMdd_HHmmss", CultureInfo.InvariantCulture);
            backupDir = Path.Combine(updDir, bakName);
            int sfx = 1;
            while (Directory.Exists(backupDir)) {
                backupDir = Path.Combine(updDir, bakName + "_" + (sfx++));
            }
            Directory.CreateDirectory(backupDir);

            var backedUp = new List<string>();
            var newlyCreated = new List<string>();
            try {
                foreach (string rel in relFiles) {
                    string relWin = rel.Replace('/', Path.DirectorySeparatorChar);
                    string stagePath = Path.Combine(stageFull, relWin);
                    string livePath = Path.Combine(rootFull, relWin);
                    string bakPath = Path.Combine(backupDir, relWin);

                    if (File.Exists(livePath)) {
                        Directory.CreateDirectory(Path.GetDirectoryName(bakPath));
                        File.Move(livePath, bakPath);
                        backedUp.Add(rel);
                    } else {
                        newlyCreated.Add(rel);
                    }

                    Directory.CreateDirectory(Path.GetDirectoryName(livePath));
                    File.Copy(stagePath, livePath, false);

                    if (testFaultAfterFileRel != null) {
                        testFaultAfterFileRel(rel);
                    }
                }
                if (logFn != null) {
                    logFn(string.Format(CultureInfo.InvariantCulture,
                        "[UPDATE] APPLY_OK old={0} new={1} files={2} backup={3}",
                        oldVersion, newVersion, relFiles.Count, backupDir));
                }
                try { Directory.Delete(stageFull, true); } catch { }
                return true;
            } catch (Exception ex) {
                error = "替换失败并已回滚：" + ex.Message;
                if (logFn != null) logFn("[UPDATE] APPLY_ERROR -> rolling back: " + ex.Message);
                for (int i = newlyCreated.Count - 1; i >= 0; i--) {
                    try {
                        string p = Path.Combine(rootFull, newlyCreated[i].Replace('/', Path.DirectorySeparatorChar));
                        if (File.Exists(p)) File.Delete(p);
                    } catch { }
                }
                for (int i = backedUp.Count - 1; i >= 0; i--) {
                    try {
                        string relWin = backedUp[i].Replace('/', Path.DirectorySeparatorChar);
                        string livePath = Path.Combine(rootFull, relWin);
                        string bakPath = Path.Combine(backupDir, relWin);
                        if (File.Exists(livePath)) File.Delete(livePath);
                        if (File.Exists(bakPath)) {
                            Directory.CreateDirectory(Path.GetDirectoryName(livePath));
                            File.Move(bakPath, livePath);
                        }
                    } catch (Exception rex) {
                        if (logFn != null) logFn("[UPDATE] ROLLBACK_WARN " + backedUp[i] + ": " + rex.Message);
                    }
                }
                if (logFn != null) logFn("[UPDATE] ROLLBACK_OK restored_files=" + backedUp.Count);
                return false;
            }
        }

        private void CleanupOldUpdateArtifacts() {
            try {
                string updDir = Path.Combine(_rootDir, "update");
                if (!Directory.Exists(updDir)) return;
                foreach (string f in Directory.GetFiles(updDir, "*.part")) {
                    try { File.Delete(f); } catch { }
                }
                foreach (string d in Directory.GetDirectories(updDir, "staging_*")) {
                    try { Directory.Delete(d, true); } catch { }
                }
                var baks = new List<DirectoryInfo>();
                foreach (string d in Directory.GetDirectories(updDir, "backup_*")) {
                    baks.Add(new DirectoryInfo(d));
                }
                baks.Sort(delegate(DirectoryInfo a, DirectoryInfo b) {
                    return b.CreationTimeUtc.CompareTo(a.CreationTimeUtc);
                });
                for (int i = 1; i < baks.Count; i++) {
                    try { baks[i].Delete(true); } catch { }
                }
            } catch { }
        }

        private void SetUpdateUiStatus(string text, UiSemanticTone tone, bool showApplyBtn) {
            RunOnUi(delegate {
                if (_isClosingOrClosed) return;
                if (_lblUpdateStatus != null) {
                    _lblUpdateStatus.Text = text;
                    _lblUpdateStatus.Foreground = FreezeBrush(ToneToColor(tone));
                }
                if (_btnApplyUpdate != null) {
                    _btnApplyUpdate.Visibility = showApplyBtn ? Visibility.Visible : Visibility.Collapsed;
                    _btnApplyUpdate.IsEnabled = showApplyBtn && !_busy && !_updateInProgress;
                }
                if (_btnCheckUpdate != null) {
                    _btnCheckUpdate.IsEnabled = !_updateInProgress;
                }
                UpdateTopUpdatePillVisual(text, tone, showApplyBtn);
            });
        }

        private void OnCheckUpdateClicked(object sender, EventArgs e) {
            StartUpdateCheck(true, false);
        }

        private void OnApplyUpdateClicked(object sender, EventArgs e) {
            ApplyStagedUpdateAndRestart(true);
        }

        private void StartUpdateCheck(bool isManual, bool autoApplyAndRestart) {
            if (_updateInProgress) return;
            _updateInProgress = true;
            _updateCancelRequested = false;

            string envFeed = Environment.GetEnvironmentVariable("GTA6_UPDATE_FEED");
            string feedUrl = ResolveUpdateFeedUrlStatic(_cliUpdateFeed, envFeed, _customUpdateFeed);

            SetUpdateUiStatus("检查更新中…", UiSemanticTone.Info, false);
            AppendLog(string.Format(CultureInfo.InvariantCulture,
                "[UPDATE] CHECK_START manual={0} auto_apply={1} local_ver={2} local_seq={3} feed={4}",
                isManual ? 1 : 0, autoApplyAndRestart ? 1 : 0, _version, _localBuildSeq, feedUrl));

            var th = new Thread(delegate() {
                bool exitAfter = autoApplyAndRestart;
                int exitCode = 0;
                try {
                    string json;
                    string fetchErr;
                    if (!FetchManifestJsonStatic(feedUrl, 5000, 15000, out json, out fetchErr)) {
                        AppendLog("[UPDATE] CHECK_FAILED: " + fetchErr);
                        string uiMsg = isManual
                            ? ("检查失败：" + fetchErr)
                            : string.Format("当前版本：{0}（离线/检查失败）", _version);
                        SetUpdateUiStatus(uiMsg, UiSemanticTone.Neutral, false);
                        exitCode = 1;
                        return;
                    }

                    UpdateManifest manifest;
                    string parseErr;
                    if (!TryParseUpdateManifestJsonStatic(json, out manifest, out parseErr)) {
                        AppendLog("[UPDATE] MANIFEST_INVALID: " + parseErr);
                        string uiMsg = isManual
                            ? ("清单无效：" + parseErr)
                            : string.Format("当前版本：{0}（清单解析失败）", _version);
                        SetUpdateUiStatus(uiMsg, UiSemanticTone.Error, false);
                        exitCode = 1;
                        return;
                    }

                    string cmpReason;
                    UpdateCompareResult cmp = CompareUpdateVersionStatic(_version, _localBuildSeq, manifest, out cmpReason);
                    AppendLog(string.Format(CultureInfo.InvariantCulture,
                        "[UPDATE] CHECK_RESULT result={0} local={1}(seq={2}) remote={3}(seq={4}) reason={5}",
                        cmp, _version, _localBuildSeq, manifest.Version, manifest.Seq, cmpReason));

                    if (cmp == UpdateCompareResult.UpToDate || cmp == UpdateCompareResult.OlderThanLocal) {
                        SetUpdateUiStatus(string.Format("已是最新（{0}）", _version), UiSemanticTone.Success, false);
                        exitCode = 0;
                        return;
                    }
                    if (cmp == UpdateCompareResult.DevSkip || cmp == UpdateCompareResult.Invalid) {
                        SetUpdateUiStatus(string.Format("当前版本：{0}（{1}）", _version, cmpReason), UiSemanticTone.Neutral, false);
                        exitCode = 0;
                        return;
                    }

                    // Update available -> download, verify SHA-256, and stage into update/staging_<ver>
                    SetUpdateUiStatus(string.Format("发现新版本 {0} → {1}，下载中 0%…", _version, manifest.Version), UiSemanticTone.Info, false);
                    string updDir = Path.Combine(_rootDir, "update");
                    Directory.CreateDirectory(updDir);
                    string partPath = Path.Combine(updDir, "download_" + SanitizeTagStatic(manifest.Version) + ".zip.part");
                    string dlErr;
                    bool dlOk = DownloadAndVerifyPackageStatic(
                        manifest.Url,
                        partPath,
                        manifest.Size,
                        manifest.Sha256,
                        10000,
                        30000,
                        delegate(int pct, long got, long tot) {
                            SetUpdateUiStatus(
                                string.Format(CultureInfo.InvariantCulture, "发现新版本 {0} → {1}，下载中 {2}%…", _version, manifest.Version, pct),
                                UiSemanticTone.Info,
                                false);
                        },
                        delegate { return _updateCancelRequested; },
                        AppendLog,
                        out dlErr);
                    if (!dlOk) {
                        AppendLog("[UPDATE] DOWNLOAD_FAILED: " + dlErr);
                        SetUpdateUiStatus("更新失败：" + dlErr, UiSemanticTone.Error, false);
                        exitCode = 1;
                        return;
                    }

                    SetUpdateUiStatus(string.Format("正在校验并解包 {0}…", manifest.Version), UiSemanticTone.Info, false);
                    string stagingDir = Path.Combine(updDir, "staging_" + SanitizeTagStatic(manifest.Version));
                    string extErr;
                    bool extOk = ExtractAndValidatePackageStatic(partPath, stagingDir, manifest.Version, out extErr);
                    try { if (File.Exists(partPath)) File.Delete(partPath); } catch { }
                    if (!extOk) {
                        AppendLog("[UPDATE] STAGE_FAILED: " + extErr);
                        SetUpdateUiStatus("更新失败：" + extErr, UiSemanticTone.Error, false);
                        exitCode = 1;
                        return;
                    }

                    lock (_updateStateLock) {
                        _stagedManifest = manifest;
                        _stagedDir = stagingDir;
                    }
                    AppendLog(string.Format(CultureInfo.InvariantCulture,
                        "[UPDATE] STAGE_READY {0} -> {1} dir={2}", _version, manifest.Version, stagingDir));

                    if (autoApplyAndRestart) {
                        exitAfter = false; // ApplyStagedUpdateAndRestart handles exit/restart
                        RunOnUi(delegate { ApplyStagedUpdateAndRestart(false); });
                        return;
                    }

                    string readyMsg = string.Format("更新就绪（{0} → {1}），点“重启更新”生效", _version, manifest.Version);
                    SetUpdateUiStatus(readyMsg, UiSemanticTone.Success, true);

                    if (isManual && !_busy) {
                        RunOnUi(delegate {
                            if (_busy) return;
                            string noteLine = string.IsNullOrWhiteSpace(manifest.Notes) ? "" : ("\n更新内容：" + manifest.Notes);
                            var ans = MessageBox.Show(
                                this,
                                string.Format("已下载并校验通过新版本：{0} → {1}{2}\n\n仅替换启动器目录小文件，绝不触碰您的游戏转译目录。\n是否立即应用更新并重启启动器？",
                                    _version, manifest.Version, noteLine),
                                "应用更新",
                                MessageBoxButton.YesNo,
                                MessageBoxImage.Information);
                            if (ans == MessageBoxResult.Yes) {
                                ApplyStagedUpdateAndRestart(true);
                            }
                        });
                    }
                } finally {
                    _updateInProgress = false;
                    RunOnUi(delegate {
                        if (_isClosingOrClosed) return;
                        if (_btnCheckUpdate != null) _btnCheckUpdate.IsEnabled = true;
                        bool hasStaged;
                        lock (_updateStateLock) { hasStaged = (_stagedManifest != null && !string.IsNullOrEmpty(_stagedDir)); }
                        if (_btnApplyUpdate != null) {
                            _btnApplyUpdate.Visibility = hasStaged ? Visibility.Visible : Visibility.Collapsed;
                            _btnApplyUpdate.IsEnabled = hasStaged && !_busy;
                        }
                        if (exitAfter) {
                            AutoExitCode = exitCode;
                            this.Close();
                        }
                    });
                }
            });
            th.IsBackground = true;
            th.Start();
        }

        private void ApplyStagedUpdateAndRestart(bool interactive) {
            if (_busy) {
                AppendLog("[UPDATE] APPLY_DEFERRED: launcher is busy (conversion or game running)");
                if (interactive) {
                    MessageBox.Show(this, "当前正在转译或运行游戏，暂不可应用更新。\n请等待结束后再点击“重启更新”。", "暂不可更新", MessageBoxButton.OK, MessageBoxImage.Information);
                } else if (_autoUpdateApply) {
                    AutoExitCode = 1;
                    this.Close();
                }
                return;
            }
            UpdateManifest manifest;
            string stagingDir;
            lock (_updateStateLock) {
                manifest = _stagedManifest;
                stagingDir = _stagedDir;
            }
            if (manifest == null || string.IsNullOrEmpty(stagingDir) || !Directory.Exists(stagingDir)) {
                SetUpdateUiStatus("未找到已就绪的更新包，请重新检查更新", UiSemanticTone.Error, false);
                if (!interactive && _autoUpdateApply) { AutoExitCode = 1; this.Close(); }
                return;
            }

            string backupDir;
            string applyErr;
            bool ok = ApplyStagedUpdateStatic(_rootDir, stagingDir, _version, manifest.Version, _busy, AppendLog, out backupDir, out applyErr, null);
            if (!ok) {
                SetUpdateUiStatus("更新失败：" + applyErr, UiSemanticTone.Error, false);
                if (interactive) {
                    MessageBox.Show(this, "应用更新失败（已自动回滚保留原版本）：\n" + applyErr, "更新失败", MessageBoxButton.OK, MessageBoxImage.Error);
                } else if (_autoUpdateApply) {
                    AutoExitCode = 1;
                    this.Close();
                }
                return;
            }

            lock (_updateStateLock) {
                _stagedManifest = null;
                _stagedDir = null;
            }

            string newExe = Path.Combine(_rootDir, "doomsday启动器.exe");
            try {
                var psi = new ProcessStartInfo();
                psi.FileName = newExe;
                psi.WorkingDirectory = _rootDir;
                psi.UseShellExecute = false;
                string relaunchMarker = Environment.GetEnvironmentVariable("GTA6_UPDATE_RELAUNCH_MARKER");
                if (!string.IsNullOrWhiteSpace(relaunchMarker)) {
                    psi.Arguments = string.Format(CultureInfo.InvariantCulture, "--post-update-marker \"{0}\"", relaunchMarker.Trim());
                }
                AppendLog("[UPDATE] RELAUNCHING new launcher: " + newExe + (string.IsNullOrEmpty(psi.Arguments) ? "" : (" " + psi.Arguments)));
                Process.Start(psi);
                AutoExitCode = 0;
                this.Close();
            } catch (Exception ex) {
                AppendLog("[UPDATE] RELAUNCH_FAILED: " + ex.Message);
                SetUpdateUiStatus("更新已替换完成，请手动重新打开启动器", UiSemanticTone.Success, false);
                if (!interactive && _autoUpdateApply) { AutoExitCode = 1; this.Close(); }
            }
        }

        private void RefreshDiskSpace() {
            if (!_outputValid || string.IsNullOrEmpty(_outputDir)) {
                _diskOk = false;
                _diskTone = UiSemanticTone.Warning;
                if (_lblDiskTitle != null) _lblDiskTitle.Text = "未选择转译目录";
                if (_lblDiskInfo != null) {
                    _lblDiskInfo.Text = "请先选择游戏转译目录（需预留 ≥ 320 GB，建议非系统盘 SSD）";
                    _lblDiskInfo.Foreground = FreezeBrush(ColWarn);
                }
                if (_lblDiskBadge != null) {
                    _lblDiskBadge.Text = "待选";
                    _lblDiskBadge.Foreground = FreezeBrush(ColWarn);
                }
                RefreshHomeTelemetryStrip();
                return;
            }
            try {
                string rootPath = Path.GetPathRoot(_outputDir);
                var di = new DriveInfo(rootPath);
                long freeBytes = di.AvailableFreeSpace;
                long alreadyUsed = GetDirSizeFast(_assetsDir) + GetDirSizeFast(_buildDir);
                long neededRemaining = IsConversionDone() ? (2L * 1024L * 1024L * 1024L) : Math.Max(10L * 1024L * 1024L * 1024L, RequiredTotalBytes - alreadyUsed);
                _diskOk = freeBytes >= neededRemaining;
                double freeGb = freeBytes / (1024.0 * 1024.0 * 1024.0);
                double needGb = neededRemaining / (1024.0 * 1024.0 * 1024.0);
                string kindTag = !string.IsNullOrEmpty(_targetDriveKind) && _targetDriveKind != "Unknown" ? ("[" + _targetDriveKind + "] ") : "";
                if (_lblDiskTitle != null) {
                    _lblDiskTitle.Text = string.Format(CultureInfo.InvariantCulture, "目标盘 {0} {1}· {2:F1} GB", rootPath, kindTag, freeGb);
                }
                if (IsConversionDone()) {
                    _diskTone = UiSemanticTone.Success;
                    if (_lblDiskInfo != null) {
                        _lblDiskInfo.Text = "已完成转译，剩余空间充足";
                        _lblDiskInfo.Foreground = FreezeBrush(ColPlat2);
                    }
                    if (_lblDiskBadge != null) {
                        _lblDiskBadge.Text = "就绪";
                        _lblDiskBadge.Foreground = FreezeBrush(ColEmeraldBright);
                    }
                } else if (_diskOk) {
                    _diskTone = UiSemanticTone.Success;
                    if (_lblDiskInfo != null) {
                        _lblDiskInfo.Text = string.Format(CultureInfo.InvariantCulture, "需预留约 {0:F1} GB — 空间充足", needGb);
                        _lblDiskInfo.Foreground = FreezeBrush(ColPlat2);
                    }
                    if (_lblDiskBadge != null) {
                        _lblDiskBadge.Text = "充足";
                        _lblDiskBadge.Foreground = FreezeBrush(ColEmeraldBright);
                    }
                } else {
                    _diskTone = UiSemanticTone.Error;
                    if (_lblDiskInfo != null) {
                        _lblDiskInfo.Text = string.Format(CultureInfo.InvariantCulture,
                            "不足所需的约 {0:F1} GB（还差 {1:F1} GB），请改选空间充足的硬盘！",
                            needGb, needGb - freeGb);
                        _lblDiskInfo.Foreground = FreezeBrush(ColErr);
                    }
                    if (_lblDiskBadge != null) {
                        _lblDiskBadge.Text = "不足";
                        _lblDiskBadge.Foreground = FreezeBrush(ColErr);
                    }
                }
            } catch (Exception ex) {
                _diskOk = false;
                _diskTone = UiSemanticTone.Error;
                if (_lblDiskTitle != null) _lblDiskTitle.Text = "磁盘检测失败";
                if (_lblDiskInfo != null) {
                    _lblDiskInfo.Text = "检测失败（" + ex.Message + "）";
                    _lblDiskInfo.Foreground = FreezeBrush(ColErr);
                }
                if (_lblDiskBadge != null) {
                    _lblDiskBadge.Text = "异常";
                    _lblDiskBadge.Foreground = FreezeBrush(ColErr);
                }
            }
            RefreshHomeTelemetryStrip();
        }

        private static long GetDirSizeFast(string dir) {
            if (string.IsNullOrEmpty(dir) || !Directory.Exists(dir)) return 0;
            long total = 0;
            try {
                foreach (string f in Directory.EnumerateFiles(dir, "*", SearchOption.AllDirectories)) {
                    try { total += new FileInfo(f).Length; } catch { }
                }
            } catch { }
            return total;
        }

        private void OnBrowseClicked(object sender, EventArgs e) {
            using (var dlg = new WinForms.FolderBrowserDialog()) {
                dlg.Description = "请选择 1.0.2.1 原始游戏目录（包含 shaders.rpf 与 levels.rpf）";
                dlg.ShowNewFolderButton = false;
                if (!string.IsNullOrEmpty(_txtSource.Text) && Directory.Exists(_txtSource.Text)) {
                    dlg.SelectedPath = _txtSource.Text;
                }
                if (dlg.ShowDialog(new WpfOwnerWindow(this)) == WinForms.DialogResult.OK) {
                    _txtSource.Text = dlg.SelectedPath;
                }
            }
        }

        private void OnBrowseOutputClicked(object sender, EventArgs e) {
            using (var dlg = new WinForms.FolderBrowserDialog()) {
                dlg.Description = "请选择游戏转译输出目录（将在此目录创建 assets\\ 与 build\\，建议选非系统盘 SSD 且剩余空间 ≥ 320 GB）";
                dlg.ShowNewFolderButton = true;
                if (!string.IsNullOrEmpty(_txtOutput.Text) && Directory.Exists(_txtOutput.Text)) {
                    dlg.SelectedPath = _txtOutput.Text;
                }
                if (dlg.ShowDialog(new WpfOwnerWindow(this)) == WinForms.DialogResult.OK) {
                    _outputAutoRecommended = false;
                    string chosen = dlg.SelectedPath;
                    // If user picked a bare drive root like D:\, automatically append doomsday so root isn't polluted
                    try {
                        string norm = NormalizeDirPath(chosen);
                        string root = Path.GetPathRoot(norm);
                        if (!string.IsNullOrEmpty(root) && string.Equals(norm.TrimEnd('\\'), root.TrimEnd('\\'), StringComparison.OrdinalIgnoreCase)) {
                            chosen = Path.Combine(root, "doomsday");
                        }
                    } catch { }
                    _txtOutput.Text = chosen;
                    if (_outputValid) {
                        SaveOutputConfig(_outputDir);
                    }
                }
            }
        }

        private void OnOutputPathChanged() {
            if (_busy || _updatingPaths) return;
            _outputAutoRecommended = false;
            HideError();
            ValidateOutputFolder();
            ValidateSourceFolder();
            RefreshUiState();
        }

        private void OnSourcePathChanged() {
            if (_busy || _updatingPaths) return;
            HideError();
            ValidateSourceFolder();
            ValidateOutputFolder();
            RefreshUiState();
        }

        private void ResetOutputPaths() {
            lock (_tokenLock) {
                _fileHashCache.Clear();
            }
            lock (_logFileLock) {
                _logFileAttached = false;
            }
            _outputDir = "";
            _assetsDir = "";
            _buildDir = "";
            _embShDir = "";
            _checkpointDir = "";
            _launcherLogPath = "";
            _profileTsvPath = "";
            _configPath = "";
            _targetDriveKind = "Unknown";
            _targetDriveIsHdd = false;
            _targetDriveDetail = "";
            _pathLenOk = true;
            _pathLenError = null;
        }

        private void ValidateOutputFolder() {
            _outputValid = false;
            _outputError = null;
            _outputIsRisky = false;
            _outputRiskReason = null;

            string raw = (_txtOutput.Text ?? "").Trim();
            if (raw.Length == 0) {
                ResetOutputPaths();
                if (_lblOutputDriveBadge != null) _lblOutputDriveBadge.Text = "未选择";
                string pkgRisk;
                if (IsRiskyOutputLocation(_rootDir, out pkgRisk)) {
                    _lblOutputStatus.Text = string.Format("提示：启动器位于{0}，请点“浏览…”选独立转译目录", pkgRisk);
                    _lblOutputStatus.Foreground = FreezeBrush(ColWarn);
                } else {
                    _lblOutputStatus.Text = "请选择转译产物存放目录（需预留 ≥ 320 GB）";
                    _lblOutputStatus.Foreground = FreezeBrush(ColPlat2);
                }
                RefreshDiskSpace();
                return;
            }

            string outFull = NormalizeDirPath(raw);
            string driveRoot = "";
            try {
                if (outFull.Length >= 3 && outFull[1] == ':' && outFull[2] == '\\' && char.IsLetter(outFull[0])) {
                    driveRoot = Path.GetPathRoot(outFull);
                }
            } catch { driveRoot = ""; }

            if (outFull.Length == 0 || string.IsNullOrEmpty(driveRoot)) {
                ResetOutputPaths();
                if (_lblOutputDriveBadge != null) _lblOutputDriveBadge.Text = "路径无效";
                _outputError = "转译目录格式无效，请选择本地磁盘上的完整目录路径（例如 E:\\doomsday）。";
                _lblOutputStatus.Text = "错误：" + _outputError;
                _lblOutputStatus.Foreground = FreezeBrush(ColErr);
                RefreshDiskSpace();
                return;
            }

            if (string.Equals(outFull.TrimEnd('\\'), driveRoot.TrimEnd('\\'), StringComparison.OrdinalIgnoreCase)) {
                ResetOutputPaths();
                if (_lblOutputDriveBadge != null) _lblOutputDriveBadge.Text = "禁选根目录";
                _outputError = "请不要直接选择磁盘根目录（例如 " + driveRoot + "），请新建或选择一个子文件夹（例如 " + Path.Combine(driveRoot, "doomsday") + "）。";
                _lblOutputStatus.Text = "错误：" + _outputError;
                _lblOutputStatus.Foreground = FreezeBrush(ColErr);
                RefreshDiskSpace();
                return;
            }

            try {
                var di = new DriveInfo(driveRoot);
                if (!di.IsReady) {
                    ResetOutputPaths();
                    if (_lblOutputDriveBadge != null) _lblOutputDriveBadge.Text = "盘符未就绪";
                    _outputError = "磁盘 " + driveRoot + " 尚未就绪或不存在，请选择可用的本地硬盘。";
                    _lblOutputStatus.Text = "错误：" + _outputError;
                    _lblOutputStatus.Foreground = FreezeBrush(ColErr);
                    RefreshDiskSpace();
                    return;
                }
            } catch {
                ResetOutputPaths();
                if (_lblOutputDriveBadge != null) _lblOutputDriveBadge.Text = "盘符无效";
                _outputError = "磁盘 " + driveRoot + " 不存在或不可访问，请重新选择游戏转译目录。";
                _lblOutputStatus.Text = "错误：" + _outputError;
                _lblOutputStatus.Foreground = FreezeBrush(ColErr);
                RefreshDiskSpace();
                return;
            }

            // Disallow nesting inside launcher internal subfolders (tools/scripts/assets/build) unless equal to _rootDir
            string rootNorm = NormalizeDirPath(_rootDir);
            if (!string.Equals(outFull, rootNorm, StringComparison.OrdinalIgnoreCase)) {
                if (IsPathInsideOrEqual(outFull, _toolsDir) ||
                    IsPathInsideOrEqual(outFull, _scriptsDir) ||
                    IsPathInsideOrEqual(outFull, _pkgAssetsDir) ||
                    IsPathInsideOrEqual(outFull, Path.Combine(_rootDir, "build"))) {
                    ResetOutputPaths();
                    if (_lblOutputDriveBadge != null) _lblOutputDriveBadge.Text = "禁止嵌套";
                    _outputError = "转译目录不能放在启动器内部子目录（tools/scripts/assets/build）中，请另选独立文件夹。";
                    _lblOutputStatus.Text = "错误：" + _outputError;
                    _lblOutputStatus.Foreground = FreezeBrush(ColErr);
                    RefreshDiskSpace();
                    return;
                }
            }

            string srcRaw = (_txtSource.Text ?? "").Trim();
            if (srcRaw.Length > 0 && IsPathOverlapping(outFull, srcRaw)) {
                ResetOutputPaths();
                if (_lblOutputDriveBadge != null) _lblOutputDriveBadge.Text = "目录重叠";
                _outputError = "游戏转译目录与原件目录重叠！请选择独立目录，避免污染 1.0.2.1 游戏原件。";
                _lblOutputStatus.Text = "错误：" + _outputError;
                _lblOutputStatus.Foreground = FreezeBrush(ColErr);
                RefreshDiskSpace();
                return;
            }

            bool pathChanged = !string.Equals(_outputDir, outFull, StringComparison.OrdinalIgnoreCase);
            _outputDir = outFull;
            _assetsDir = Path.Combine(_outputDir, "assets");
            _buildDir = Path.Combine(_outputDir, "build");
            _embShDir = Path.Combine(_buildDir, "emb_shaders");
            _checkpointDir = Path.Combine(_buildDir, "checkpoints");
            _launcherLogPath = Path.Combine(_buildDir, "launcher.log");
            _profileTsvPath = Path.Combine(_buildDir, "profile_metrics.tsv");
            _configPath = Path.Combine(_buildDir, "launcher_config.txt");
            if (pathChanged) {
                lock (_tokenLock) {
                    _fileHashCache.Clear();
                }
                lock (_logFileLock) {
                    _logFileAttached = false;
                }
            }

            CheckInstallPathLength();
            if (!_pathLenOk) {
                if (_lblOutputDriveBadge != null) _lblOutputDriveBadge.Text = "路径过长";
                _outputError = _pathLenError;
                _lblOutputStatus.Text = "错误：" + _pathLenError;
                _lblOutputStatus.Foreground = FreezeBrush(ColErr);
                RefreshDiskSpace();
                return;
            }

            NativeWin32.ProbeDriveStorageKind(driveRoot, out _targetDriveKind, out _targetDriveIsHdd, out _targetDriveDetail);
            _outputIsRisky = IsRiskyOutputLocation(_outputDir, out _outputRiskReason);
            _outputValid = true;
            if (_lblOutputDriveBadge != null) {
                _lblOutputDriveBadge.Text = (!string.IsNullOrEmpty(_targetDriveKind) && _targetDriveKind != "Unknown") ? _targetDriveKind : "分离存放";
            }
            RefreshDiskSpace();

            bool hasExisting = HasExistingCookedData(_outputDir);
            if (hasExisting) {
                int doneSteps = CountCompletedSteps();
                _lblOutputStatus.Text = string.Format("✓ 已有转译目录（{0}，{1}/{2} 步就绪）",
                    _targetDriveKind, doneSteps, TotalSteps);
                _lblOutputStatus.Foreground = FreezeBrush(ColEmeraldBright);
            } else if (_outputIsRisky) {
                _lblOutputStatus.Text = string.Format("注意：位于{0}，建议改到其他空间充足的硬盘", _outputRiskReason);
                _lblOutputStatus.Foreground = FreezeBrush(ColWarn);
            } else if (_outputAutoRecommended) {
                _lblOutputStatus.Text = string.Format("✓ 已推荐 {0} 独立转译目录", _targetDriveKind);
                _lblOutputStatus.Foreground = FreezeBrush(ColEmeraldBright);
            } else {
                string sameNote = string.Equals(outFull, rootNorm, StringComparison.OrdinalIgnoreCase) ? "与启动器同目录" : "独立转译目录";
                _lblOutputStatus.Text = string.Format("✓ {0} [{1}]", sameNote, _targetDriveKind);
                _lblOutputStatus.Foreground = FreezeBrush(ColEmeraldBright);
            }
        }

        private void ValidateSourceFolder() {
            _sourceValid = false;
            _sourceError = null;
            _resolvedExePath = null;

            string raw = (_txtSource.Text ?? "").Trim();
            if (raw.Length == 0) {
                _lblSourceStatus.Text = "请选择原版 1.0.2.1 游戏目录（含 shaders.rpf 与 levels.rpf）";
                _lblSourceStatus.Foreground = FreezeBrush(ColPlat2);
                return;
            }
            if (!Directory.Exists(raw)) {
                _sourceError = "目录不存在，请重新选择 1.0.2.1 原版游戏目录。";
                _lblSourceStatus.Text = "错误：" + _sourceError;
                _lblSourceStatus.Foreground = FreezeBrush(ColErr);
                ShowError(_sourceError);
                return;
            }
            string srcFull = Path.GetFullPath(raw).TrimEnd('\\', '/');
            if (IsPathOverlapping(srcFull, _rootDir)) {
                _sourceError = "原件目录与启动器所在目录重叠！请将本测试包解压到独立目录，不要放在原件目录里面。";
                _lblSourceStatus.Text = "错误：" + _sourceError;
                _lblSourceStatus.Foreground = FreezeBrush(ColErr);
                ShowError(_sourceError);
                return;
            }
            string outRaw = (_txtOutput != null ? (_txtOutput.Text ?? "").Trim() : "");
            if (outRaw.Length > 0 && IsPathOverlapping(srcFull, outRaw)) {
                _sourceError = "原件目录与游戏转译目录重叠！请将游戏转译目录选为独立文件夹，避免污染原件目录。";
                _lblSourceStatus.Text = "错误：" + _sourceError;
                _lblSourceStatus.Foreground = FreezeBrush(ColErr);
                ShowError(_sourceError);
                return;
            }
            if (_inputs.Count == 0) {
                _sourceError = "缺少 scripts\\inputs.csv 清单文件，请重新完整解压测试包。";
                _lblSourceStatus.Text = "错误：" + _sourceError;
                _lblSourceStatus.Foreground = FreezeBrush(ColErr);
                ShowError(_sourceError);
                return;
            }

            string exeBak = Path.Combine(srcFull, "game_scarlett_master.exe.bak");
            string exeOrig = Path.Combine(srcFull, "game_scarlett_master.exe");
            string exePath = File.Exists(exeBak) ? exeBak : (File.Exists(exeOrig) ? exeOrig : null);
            if (exePath == null || !File.Exists(Path.Combine(srcFull, "shaders.rpf")) || !File.Exists(Path.Combine(srcFull, "levels.rpf"))) {
                _sourceError = "该目录不是有效的 1.0.2.1 原件目录（缺少 game_scarlett_master.exe / shaders.rpf / levels.rpf）。";
                _lblSourceStatus.Text = "错误：" + _sourceError;
                _lblSourceStatus.Foreground = FreezeBrush(ColErr);
                ShowError(_sourceError);
                return;
            }

            int missingCount = 0;
            string firstMissing = null;
            int sizeMismatchCount = 0;
            string firstMismatch = null;
            foreach (var item in _inputs) {
                string full = string.Equals(item.RelPath, "game_scarlett_master.exe.bak", StringComparison.OrdinalIgnoreCase)
                    ? exePath
                    : Path.Combine(srcFull, item.RelPath.Replace('/', '\\'));
                if (!File.Exists(full)) {
                    missingCount++;
                    if (firstMissing == null) firstMissing = item.RelPath;
                } else {
                    long actualLen = new FileInfo(full).Length;
                    if (actualLen != item.Bytes) {
                        sizeMismatchCount++;
                        if (firstMismatch == null) {
                            firstMismatch = string.Format("{0}（期望 {1:N0} 字节，实际 {2:N0} 字节）", item.RelPath, item.Bytes, actualLen);
                        }
                    }
                }
            }

            if (missingCount > 0) {
                _sourceError = string.Format("原件目录缺少 {0} 个文件（例如：{1}），请确认 1.0.2.1 原版文件完整。", missingCount, firstMissing);
                _lblSourceStatus.Text = "错误：" + _sourceError;
                _lblSourceStatus.Foreground = FreezeBrush(ColErr);
                ShowError(_sourceError);
                return;
            }
            if (sizeMismatchCount > 0) {
                _sourceError = string.Format("有 {0} 个文件大小与 1.0.2.1 原版不符，可能不是 1.0.2.1 版本：{1}", sizeMismatchCount, firstMismatch);
                _lblSourceStatus.Text = "错误：" + _sourceError;
                _lblSourceStatus.Foreground = FreezeBrush(ColErr);
                ShowError(_sourceError);
                return;
            }

            _resolvedExePath = exePath;
            _sourceValid = true;
            HideError();
            SaveSourceConfig(srcFull);
            _lblSourceStatus.Text = string.Format("✓ 已通过 {0}/{0} 项 1.0.2.1 预检（只读）", _inputs.Count);
            _lblSourceStatus.Foreground = FreezeBrush(ColEmeraldBright);
        }

        private string GetInstallToken() {
            int wave = (_adapter != null && _adapter.Wave > 0) ? _adapter.Wave : 32;
            return string.Format("v3:{0}:{1}:w{2}", _version, _inputsHash, wave);
        }

        private string GetToolSha256(string toolFileName) {
            lock (_tokenLock) {
                string cached;
                if (_toolHashCache.TryGetValue(toolFileName, out cached)) return cached;
                string p = Path.Combine(_toolsDir, toolFileName);
                string h = File.Exists(p) ? ComputeFileSha256(p, null) : "";
                _toolHashCache[toolFileName] = h;
                return h;
            }
        }

        private string GetCachedFileSha256(string path, long minBytes) {
            if (string.IsNullOrEmpty(path) || !File.Exists(path)) return "";
            var fi = new FileInfo(path);
            if (fi.Length < minBytes) return "";
            string cacheKey = string.Format(CultureInfo.InvariantCulture, "{0}|{1}|{2}", path, fi.Length, fi.LastWriteTimeUtc.Ticks);
            lock (_tokenLock) {
                string cached;
                if (_fileHashCache.TryGetValue(cacheKey, out cached)) return cached;
            }
            string h = ComputeFileSha256(path, null);
            lock (_tokenLock) {
                _fileHashCache[cacheKey] = h;
            }
            return h;
        }

        private string GetCpuProfile() {
            return (_cpu != null && _cpu.Parsed && !string.IsNullOrEmpty(_cpu.Profile)) ? _cpu.Profile : "compat";
        }

        private string GetCpuSig() {
            return (_cpu != null && _cpu.Parsed && !string.IsNullOrEmpty(_cpu.Sig)) ? _cpu.Sig : "compat";
        }

        internal static bool HasG6prFooter(string rpfPath) {
            try {
                if (string.IsNullOrEmpty(rpfPath) || !File.Exists(rpfPath)) return false;
                var fi = new FileInfo(rpfPath);
                if (fi.Length < 48) return false;
                byte[] tail = new byte[8];
                using (var fs = new FileStream(rpfPath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite)) {
                    fs.Seek(-8, SeekOrigin.End);
                    int n = fs.Read(tail, 0, 8);
                    if (n != 8) return false;
                }
                return Encoding.ASCII.GetString(tail) == "G6PRFT01";
            } catch {
                return false;
            }
        }

        internal static bool IsMarkerTokenMatch(string markerPath, string expectedToken) {
            if (string.IsNullOrEmpty(markerPath) || string.IsNullOrEmpty(expectedToken) || !File.Exists(markerPath)) {
                return false;
            }
            string exp = expectedToken.TrimStart('\uFEFF').Trim();
            if (exp.Length == 0) return false;
            try {
                string actual = File.ReadAllText(markerPath, Encoding.UTF8).TrimStart('\uFEFF').Trim();
                return string.Equals(actual, exp, StringComparison.Ordinal);
            } catch {
                return false;
            }
        }

        internal static string GetTtpfPackMarkerPath(string checkpointDir, string relPath) {
            string normRel = (relPath ?? "").Replace('\\', '/');
            return Path.Combine(checkpointDir, "ttpf_" + SafeKey(normRel) + ".done");
        }

        // Exact O(1) 56-byte structural check matching the cooked TTPF header layout.
        // Never reads full payloads, never hashes big archives, and never compares cooked size against source size.
        internal static bool IsValidCookedTtpfFile(string path, out string reason) {
            reason = null;
            if (string.IsNullOrEmpty(path) || !File.Exists(path)) {
                reason = "文件缺失";
                return false;
            }
            try {
                var fi = new FileInfo(path);
                long fileLen = fi.Length;
                if (fileLen < 256) {
                    reason = "空文件或明显截断";
                    return false;
                }
                using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite)) {
                    byte[] hdr = new byte[16];
                    if (ReadExact(fs, hdr, 0, 16) != 16) {
                        reason = "读取 RDS5 头失败";
                        return false;
                    }
                    if (hdr[0] != (byte)'R' || hdr[1] != (byte)'D' || hdr[2] != (byte)'S' || hdr[3] != (byte)'5') {
                        reason = "非 RDS5 贴图包头";
                        return false;
                    }
                    ulong cnt = BitConverter.ToUInt32(hdr, 4);
                    if (cnt < 2UL || cnt > 16777216UL) {
                        reason = "RDS5 索引计数无效";
                        return false;
                    }
                    ulong hdrQ1 = BitConverter.ToUInt64(hdr, 8);
                    ulong uncompTotal = hdrQ1 & ((1UL << 40) - 1UL);
                    if (uncompTotal == 0UL) {
                        reason = "RDS5 未压缩总长为 0";
                        return false;
                    }
                    ulong idxAreaEnd = 16UL + cnt * 8UL + 16UL;
                    ulong expectedC0Off = (idxAreaEnd + 255UL) & ~255UL;
                    if ((ulong)fileLen <= expectedC0Off) {
                        reason = "文件在块 0 之前截断";
                        return false;
                    }

                    byte[] idx0Raw = new byte[8];
                    if (ReadExact(fs, idx0Raw, 0, 8) != 8) {
                        reason = "读取块 0 索引失败";
                        return false;
                    }
                    ulong idx0 = BitConverter.ToUInt64(idx0Raw, 0);
                    ulong c0Off = (idx0 & 0x03FFFFFFUL) * 256UL;
                    ulong c0Codec4 = (idx0 >> 26) & 0xFUL;
                    if (c0Off != expectedC0Off || c0Codec4 != 0UL) {
                        reason = "块 0 偏移或编码标记无效";
                        return false;
                    }

                    long sentinelOff = (long)(16UL + (cnt - 1UL) * 8UL);
                    fs.Seek(sentinelOff, SeekOrigin.Begin);
                    byte[] tail24 = new byte[24];
                    if (ReadExact(fs, tail24, 0, 24) != 24) {
                        reason = "读取索引哨兵与 ETPF 摘要失败";
                        return false;
                    }
                    ulong sentinel = BitConverter.ToUInt64(tail24, 0);
                    ulong sentinelEnd = (sentinel & 0x03FFFFFFUL) * 256UL;
                    if (sentinelEnd <= c0Off || (ulong)fileLen != sentinelEnd) {
                        reason = "文件明显截断或长度与索引哨兵不符";
                        return false;
                    }
                    // trailer16 starts at tail24[8..24]
                    if (tail24[8] != (byte)'E' || tail24[9] != (byte)'T' || tail24[10] != (byte)'P' || tail24[11] != (byte)'F' || tail24[15] != 0x50) {
                        reason = "缺少 PC 已转换 ETPF(0x50) 标记";
                        return false;
                    }

                    fs.Seek((long)c0Off, SeekOrigin.Begin);
                    byte[] c0Head8 = new byte[8];
                    if (ReadExact(fs, c0Head8, 0, 8) != 8) {
                        reason = "读取块 0 ETPF 头失败";
                        return false;
                    }
                    for (int i = 0; i < 8; i++) {
                        if (c0Head8[i] != tail24[8 + i]) {
                            reason = "块 0 ETPF 头与索引尾摘要不一致";
                            return false;
                        }
                    }
                    return true;
                }
            } catch (Exception ex) {
                reason = "读取失败(" + ex.GetType().Name + ")";
                return false;
            }
        }

        private static int ReadExact(FileStream fs, byte[] buf, int offset, int count) {
            int total = 0;
            while (total < count) {
                int n = fs.Read(buf, offset + total, count - total);
                if (n <= 0) break;
                total += n;
            }
            return total;
        }

        internal static bool CheckStep3OutputsCompleteStatic(
            IList<string> expectedTtpfRelPaths,
            string assetsDir,
            string checkpointDir,
            string expectedStep3Token,
            out string failDetail)
        {
            failDetail = null;
            if (expectedTtpfRelPaths == null || expectedTtpfRelPaths.Count == 0) {
                failDetail = "inputs.csv 未列出任何 .ttpf 贴图包";
                return false;
            }
            if (string.IsNullOrEmpty(assetsDir) || string.IsNullOrEmpty(checkpointDir)) {
                failDetail = "转译输出或断点目录未初始化";
                return false;
            }
            if (string.IsNullOrEmpty(expectedStep3Token) || expectedStep3Token.Trim().Length == 0) {
                failDetail = "第 3 步断点令牌无效";
                return false;
            }
            for (int i = 0; i < expectedTtpfRelPaths.Count; i++) {
                string rel = (expectedTtpfRelPaths[i] ?? "").Replace('\\', '/').Trim();
                if (rel.Length == 0) {
                    failDetail = "inputs.csv 含空 .ttpf 路径";
                    return false;
                }
                string dstPath = Path.Combine(assetsDir, rel.Replace('/', '\\'));
                string badReason;
                if (!IsValidCookedTtpfFile(dstPath, out badReason)) {
                    failDetail = rel + "（" + badReason + "）";
                    return false;
                }
                string packMarker = GetTtpfPackMarkerPath(checkpointDir, rel);
                if (!IsMarkerTokenMatch(packMarker, expectedStep3Token)) {
                    failDetail = rel + "（逐包断点缺失或令牌不匹配）";
                    return false;
                }
            }
            return true;
        }

        internal static bool IsStep3DoneStatic(
            IList<string> expectedTtpfRelPaths,
            string assetsDir,
            string checkpointDir,
            string expectedStep3Token,
            out string failDetail)
        {
            failDetail = null;
            if (string.IsNullOrEmpty(checkpointDir)) {
                failDetail = "断点目录未初始化";
                return false;
            }
            string step3Marker = Path.Combine(checkpointDir, "step3.done");
            if (!IsMarkerTokenMatch(step3Marker, expectedStep3Token)) {
                failDetail = File.Exists(step3Marker) ? "step3.done 令牌不匹配" : "step3.done 缺失";
                return false;
            }
            return CheckStep3OutputsCompleteStatic(expectedTtpfRelPaths, assetsDir, checkpointDir, expectedStep3Token, out failDetail);
        }

        private string GetPsoManifestArchivePath() {
            return Path.Combine(_scriptsDir, "gfx_pso_manifest.tsv.gz");
        }

        private string GetManifestSha256() {
            return GetCachedFileSha256(GetPsoManifestArchivePath(), 1);
        }

        private string GetCookedShadersRpfHash() {
            if (string.IsNullOrEmpty(_assetsDir)) return "";
            string p = Path.Combine(_assetsDir, "shaders.rpf");
            if (!HasG6prFooter(p)) return "";
            return GetCachedFileSha256(p, 4096);
        }

        private string GetEmbShaderHash(int which) {
            if (string.IsNullOrEmpty(_embShDir)) return "";
            string fn = which == 0 ? "embedded_sh0_w64.bin" : "embedded_sh1_w64.bin";
            return GetCachedFileSha256(Path.Combine(_embShDir, fn), 256);
        }

        private string GetD3D12CoreHash() {
            if (!string.IsNullOrEmpty(_assetsDir)) {
                string dst = Path.Combine(_assetsDir, "d3d12", "D3D12Core.dll");
                if (File.Exists(dst)) return GetCachedFileSha256(dst, 4096);
            }
            if (!string.IsNullOrEmpty(_rootDir)) {
                string pkg = Path.Combine(_rootDir, "d3d12", "D3D12Core.dll");
                if (File.Exists(pkg)) return GetCachedFileSha256(pkg, 4096);
            }
            return "";
        }

        internal static string ComputeStepTokenStatic(
            int step,
            string inputsHash,
            int wave,
            string rpf9CookerSha,
            string binkCookerSha,
            string shaderCompilerSha,
            string dxilSha,
            string peRelinkerSha,
            string d3d12CoreSha,
            string manifestSha,
            string cpuSig,
            string adapterId,
            string driverHex,
            string cookedShadersSha,
            string emb0Sha,
            string emb1Sha)
        {
            switch (step) {
                case 1:
                    return string.Format("v3:s1:{0}", inputsHash);
                case 2:
                    return string.Format("v3:s2:{0}:{1}", inputsHash, rpf9CookerSha);
                case 3:
                    return string.Format("v3:s3:{0}:{1}", inputsHash, rpf9CookerSha);
                case 4:
                    return string.Format("v3:s4:{0}:{1}", inputsHash, rpf9CookerSha);
                case 5:
                    return string.Format("v3:s5:{0}:{1}:scan-dir", inputsHash, binkCookerSha);
                case 6:
                    // Step 6: shader_compiler + rpf9_cooker cook-shaders (G6PR shaders.rpf + R2-03 SGD2 im + Sh#1/Sh#2)
                    return string.Format("v3:s6:{0}:w{1}:{2}:{3}:{4}:{5}",
                        inputsHash, wave, shaderCompilerSha, dxilSha, rpf9CookerSha, manifestSha);
                case 7:
                    // Step 7: pe_relinker embeds Sh#1/Sh#2 and CPU profile; CPU swap invalidates ONLY Step 7 (~1s).
                    return string.Format("v3:s7:{0}:{1}:{2}:{3}:{4}",
                        inputsHash, peRelinkerSha, cpuSig, emb0Sha, emb1Sha);
                case 8:
                    // Step 8: real assets\doomsday.exe --prewarm-pso v6 bound to GPU, driver, wave, cooked G6PR shaders.rpf, Sh#1/Sh#2, manifest, bundled D3D12Core.dll
                    return string.Format("v4-ingame:s8:{0}:{1}:w{2}:{3}:{4}:{5}:{6}:{7}",
                        adapterId, driverHex, wave, cookedShadersSha, emb0Sha, emb1Sha, manifestSha, d3d12CoreSha);
                default:
                    return string.Format("v3:s{0}:{1}:w{2}", step, inputsHash, wave);
            }
        }

        // Previous rpf9_cooker.exe (0.0.1-0.0.4) produced byte-identical RPF9/TTPF/G6RG/G6PR outputs
        // and differed only in lacking D3D12 Agility SDK PE exports (D3D12SDKVersion/D3D12SDKPath),
        // which caused Windows 10 inbox D3D12Core.dll to reject SM 6.6 root signature flags 0xc01 in Step 6.
        // Map ONLY the exact 0.0.5 Agility-SDK-only rebuild SHA back to the 0.0.1-0.0.4 SHA in step
        // checkpoint tokens so existing users never re-cook ~250 GB of unchanged assets (while any
        // future functional change to rpf9_cooker.exe produces a different SHA and properly invalidates).
        internal const string LegacyByteIdenticalRpf9CookerSha256 =
            "6A9055E4B104C1720DE24E192C03DDDF80C8C432D2A1FDC5984235AD88C38EB1";
        internal const string AgilityOnlyRebuildRpf9CookerSha256 =
            "2C706E56C9FD18844CB109DEFB47C84897714A7F9A05C164113BFD93EF3E5522";

        // Previous bink_cooker.exe (0.0.1-0.0.5) produced compatible PC H.264 MP4 + index.bin outputs;
        // 0.0.6 upgrades only the encoder backend (cross-vendor native D3D12 Video Encoder + Agility SDK
        // 1.621.0), fast RPF scan, and weighted progress reporting. Map ONLY the exact 0.0.6 workspace
        // rebuild SHA back to the 0.0.1-0.0.5 SHA in Step 5 checkpoint tokens so players who already
        // finished Step 5 never re-encode all 789 movies (while interrupted Step 5 runs skip existing .mp4s).
        internal const string LegacyByteIdenticalBinkCookerSha256 =
            "17036D24F5657C5AB70A807AF68181E6BC853572F6DE968F95CA99A85C49AD84";
        internal const string D3d12HwRebuildBinkCookerSha256 =
            "60E9A89F940538C609773F7D4876E15939C2FAB0B00587CA0E53273FB044A1B4";

        internal static string CanonicalizeToolShaForTokenStatic(string toolName, string actualSha) {
            if (string.Equals(toolName, "rpf9_cooker.exe", StringComparison.OrdinalIgnoreCase) &&
                string.Equals(actualSha, AgilityOnlyRebuildRpf9CookerSha256, StringComparison.OrdinalIgnoreCase)) {
                return LegacyByteIdenticalRpf9CookerSha256;
            }
            if (string.Equals(toolName, "bink_cooker.exe", StringComparison.OrdinalIgnoreCase) &&
                string.Equals(actualSha, D3d12HwRebuildBinkCookerSha256, StringComparison.OrdinalIgnoreCase)) {
                return LegacyByteIdenticalBinkCookerSha256;
            }
            return actualSha ?? "";
        }

        private string GetStepToken(int step) {
            int wave = (_adapter != null && _adapter.Wave > 0) ? _adapter.Wave : 32;
            string adId = _adapter != null ? _adapter.AdapterId : "";
            string drv = _adapter != null ? (_adapter.DriverHex ?? "") : "";
            return ComputeStepTokenStatic(
                step,
                _inputsHash,
                wave,
                CanonicalizeToolShaForTokenStatic("rpf9_cooker.exe", GetToolSha256("rpf9_cooker.exe")),
                CanonicalizeToolShaForTokenStatic("bink_cooker.exe", GetToolSha256("bink_cooker.exe")),
                GetToolSha256("shader_compiler.exe"),
                GetToolSha256("dxil.dll"),
                GetToolSha256("pe_relinker.exe"),
                step == 8 ? GetD3D12CoreHash() : "",
                GetManifestSha256(),
                GetCpuSig(),
                adId,
                drv,
                step == 8 ? GetCookedShadersRpfHash() : "",
                (step == 7 || step == 8) ? GetEmbShaderHash(0) : "",
                (step == 7 || step == 8) ? GetEmbShaderHash(1) : "");
        }

        private bool CheckStepOutputsExist(int step) {
            if (string.IsNullOrEmpty(_assetsDir) || string.IsNullOrEmpty(_checkpointDir)) return false;
            int wave = (_adapter != null && _adapter.Wave > 0) ? _adapter.Wave : 32;
            switch (step) {
                case 1:
                    return File.Exists(Path.Combine(_checkpointDir, "step1_verified.tsv"));
                case 2:
                    return File.Exists(Path.Combine(_assetsDir, "pc_rpf9_signatures.tsv"));
                case 3: {
                    string unusedDetail;
                    return CheckStep3OutputsCompleteStatic(
                        GetExpectedTtpfRelPathsStatic(_inputs),
                        _assetsDir,
                        _checkpointDir,
                        ExpectedStepToken(3),
                        out unusedDetail);
                }
                case 4:
                    if (!File.Exists(Path.Combine(_assetsDir, "pc_rt_geom_signatures.tsv"))) return false;
                    string gDir = Path.Combine(_assetsDir, "pc_rt_geom");
                    foreach (string rel in GeomRpfs) {
                        string gp = Path.Combine(gDir, Path.GetFileNameWithoutExtension(rel) + ".g6rg");
                        if (!File.Exists(gp) || new FileInfo(gp).Length < 64) return false;
                    }
                    return true;
                case 5: {
                    string idxBin = Path.Combine(_assetsDir, "movies_pc", "index.bin");
                    return File.Exists(idxBin) && new FileInfo(idxBin).Length >= 16;
                }
                case 6: {
                    string cookedShaders = Path.Combine(_assetsDir, "shaders.rpf");
                    string sh0 = Path.Combine(_embShDir, "embedded_sh0_w64.bin");
                    string sh1 = Path.Combine(_embShDir, "embedded_sh1_w64.bin");
                    return HasG6prFooter(cookedShaders)
                        && File.Exists(sh0) && new FileInfo(sh0).Length >= 256
                        && File.Exists(sh1) && new FileInfo(sh1).Length >= 256;
                }
                case 7: {
                    string exe = Path.Combine(_assetsDir, "doomsday.exe");
                    return File.Exists(exe) && new FileInfo(exe).Length >= 4096;
                }
                case 8: {
                    string cachePath = Path.Combine(_buildDir, string.Format("pso_cache_w{0}_v6.bin", wave));
                    return File.Exists(cachePath) && new FileInfo(cachePath).Length >= 4096;
                }
                default:
                    return true;
            }
        }

        private string GetPsoToken() {
            return GetStepToken(8);
        }

        private string GetPsoEverToken() {
            int wave = (_adapter != null && _adapter.Wave > 0) ? _adapter.Wave : 32;
            return string.Format("v4-ingame:ever:w{0}:{1}:{2}:{3}:{4}:{5}",
                wave,
                GetCookedShadersRpfHash(),
                GetEmbShaderHash(0),
                GetEmbShaderHash(1),
                GetManifestSha256(),
                GetD3D12CoreHash());
        }

        private string CheckpointPath(int step) {
            return Path.Combine(_checkpointDir, string.Format("step{0}.done", step));
        }

        private string ExpectedStepToken(int step) {
            return GetStepToken(step);
        }

        private bool IsStepDone(int step) {
            if (string.IsNullOrEmpty(_checkpointDir) || string.IsNullOrEmpty(_buildDir) || string.IsNullOrEmpty(_assetsDir)) {
                return false;
            }
            string p = CheckpointPath(step);
            if (!File.Exists(p)) return false;
            try {
                if (step == 8) {
                    if (string.IsNullOrEmpty(GetCookedShadersRpfHash()) ||
                        string.IsNullOrEmpty(GetEmbShaderHash(0)) ||
                        string.IsNullOrEmpty(GetEmbShaderHash(1))) {
                        return false;
                    }
                }
                if (!IsMarkerTokenMatch(p, ExpectedStepToken(step))) return false;
                return CheckStepOutputsExist(step);
            } catch {
                return false;
            }
        }

        private string DescribeStepPendingReason(int step) {
            if (string.IsNullOrEmpty(_checkpointDir)) return "未设置转译目录";
            string p = CheckpointPath(step);
            if (!File.Exists(p)) return "无断点文件(step" + step + ".done缺失)";
            try {
                string actual = File.ReadAllText(p, Encoding.UTF8).TrimStart('\uFEFF').Trim();
                if (step == 3) {
                    string step3Detail;
                    if (!CheckStep3OutputsCompleteStatic(
                        GetExpectedTtpfRelPathsStatic(_inputs),
                        _assetsDir,
                        _checkpointDir,
                        ExpectedStepToken(3),
                        out step3Detail)) {
                        return "贴图库缺失/截断或逐包断点不匹配：" + step3Detail;
                    }
                } else if (!CheckStepOutputsExist(step)) {
                    return step == 8 ? "PSO v6 缓存文件缺失" : "产物文件/G6PR 尾或签名清单缺失";
                }
                if (step == 8) {
                    return "PSO v6 指纹变更(G6PR shaders.rpf/清单/工具/驱动更新)";
                }
                string expected = ExpectedStepToken(step);
                return string.Format("工具或输入指纹更新(old={0}, new={1})",
                    actual.Length > 48 ? actual.Substring(0, 48) + "..." : actual,
                    expected.Length > 48 ? expected.Substring(0, 48) + "..." : expected);
            } catch {
                return "断点文件读取失败";
            }
        }

        private void MarkStepDone(int step) {
            lock (_tokenLock) {
                Directory.CreateDirectory(_checkpointDir);
                string token = ExpectedStepToken(step);
                if (step == 3) {
                    string step3Err;
                    if (!CheckStep3OutputsCompleteStatic(
                        GetExpectedTtpfRelPathsStatic(_inputs),
                        _assetsDir,
                        _checkpointDir,
                        token,
                        out step3Err)) {
                        throw new InvalidOperationException("第 3 步预期 .ttpf 贴图包不齐全或校验未通过，拒绝写入 step3.done：" + step3Err);
                    }
                }
                string p = CheckpointPath(step);
                string tmp = p + ".tmp";
                File.WriteAllText(tmp, token, new UTF8Encoding(false));
                if (File.Exists(p)) File.Delete(p);
                File.Move(tmp, p);
                if (step == 7) {
                    File.WriteAllText(Path.Combine(_buildDir, "converted.txt"), GetInstallToken(), new UTF8Encoding(false));
                } else if (step == 8) {
                    int wave = (_adapter != null && _adapter.Wave > 0) ? _adapter.Wave : 32;
                    File.WriteAllText(Path.Combine(_buildDir, string.Format("pso_cache_w{0}_v6.bin.ready", wave)), token, new UTF8Encoding(false));
                    File.WriteAllText(Path.Combine(_checkpointDir, "step8_ever.done"), GetPsoEverToken(), new UTF8Encoding(false));
                }
            }
        }

        private bool IsCoreStepsDone() {
            if (!_outputValid || string.IsNullOrEmpty(_assetsDir)) return false;
            for (int s = 1; s <= 7; s++) {
                if (!IsStepDone(s)) return false;
            }
            return File.Exists(Path.Combine(_assetsDir, "doomsday.exe"))
                && HasG6prFooter(Path.Combine(_assetsDir, "shaders.rpf"));
        }

        private bool IsConversionDone() {
            return IsCoreStepsDone() && IsStepDone(8);
        }

        private bool IsReadyToPlayWithAutoPso() {
            if (!IsCoreStepsDone()) return false;
            if (IsStepDone(8)) return true;
            // Already finished v6 once previously (including legacy v3:ever before real-exe prewarm migration),
            // and now GPU / driver / prewarm mode changed -> allow clicking "开始游戏" to auto-precompile ONLY Step 8.
            string everPath = Path.Combine(_checkpointDir, "step8_ever.done");
            if (File.Exists(everPath)) {
                string v = File.ReadAllText(everPath, Encoding.UTF8).Trim();
                if (string.Equals(v, GetPsoEverToken(), StringComparison.Ordinal)) return true;
                if (v.StartsWith("v3:ever:", StringComparison.Ordinal)) return true;
            }
            return false;
        }

        private int CountCompletedSteps() {
            if (!_outputValid) return 0;
            int n = 0;
            for (int s = 1; s <= TotalSteps; s++) {
                if (IsStepDone(s)) n++;
            }
            return n;
        }

        private void RefreshUiState() {
            if (!Dispatcher.CheckAccess()) {
                RunOnUi(RefreshUiState);
                return;
            }
            bool gpuOk = _adapter != null && _adapter.Ok;
            bool cpuOk = _cpu != null && _cpu.Parsed && _cpu.Ok;
            bool hwOk = gpuOk && cpuOk;
            bool allDone = IsConversionDone();
            bool playReady = hwOk && _outputValid && _pathLenOk && IsReadyToPlayWithAutoPso();

            if (!_outputValid && !string.IsNullOrEmpty(_outputError)) {
                ShowErrorImmediate(_outputError);
            } else if (!_pathLenOk) {
                ShowErrorImmediate(_pathLenError);
            } else if (!gpuOk && _adapter != null) {
                string miss = !string.IsNullOrEmpty(_adapter.ProbeError) ? _adapter.ProbeError : ("当前显卡不满足运行要求，缺少：" + _adapter.Missing + "。请升级显卡驱动或更换支持的显卡。");
                ShowErrorImmediate(miss);
            } else if (!cpuOk && _cpu != null) {
                string miss = string.IsNullOrEmpty(_cpu.Missing) ? "未能确认 CPU 指令集支持" : ("当前处理器不满足最低指令集要求，缺少：" + _cpu.Missing + "（需要支持 AVX2/FMA/BMI1/BMI2/ADX 的处理器）。");
                ShowErrorImmediate(miss);
            } else if (!_sourceValid && !string.IsNullOrEmpty(_sourceError) && !IsCoreStepsDone()) {
                ShowErrorImmediate(_sourceError);
            } else {
                HideErrorImmediate();
            }

            _txtSource.IsEnabled = !_busy;
            _btnBrowse.IsEnabled = !_busy;
            _txtOutput.IsEnabled = !_busy;
            _btnBrowseOutput.IsEnabled = !_busy;
            if (_cmbDisplayMode != null) _cmbDisplayMode.IsEnabled = !_busy;
            if (_txtCustomRes != null) _txtCustomRes.IsEnabled = !_busy;
            if (_btnApplyCustomRes != null) _btnApplyCustomRes.IsEnabled = !_busy;
            if (_btnApplyUpdate != null) {
                bool hasStaged;
                lock (_updateStateLock) { hasStaged = (_stagedManifest != null && !string.IsNullOrEmpty(_stagedDir)); }
                _btnApplyUpdate.Visibility = hasStaged ? Visibility.Visible : Visibility.Collapsed;
                _btnApplyUpdate.IsEnabled = hasStaged && !_busy && !_updateInProgress;
            }
            _btnExportLogs.IsEnabled = true;

            if (_busy) {
                _btnConvert.IsEnabled = false;
                _btnPlay.IsEnabled = false;
                SetConvertingVisualMode(!_isGameRunning);
                if (!_isGameRunning && _lblHomeEyebrow != null) {
                    _lblHomeEyebrow.Text = "DAG PARALLEL PIPELINE · CHECKPOINT PROTECTED";
                }
                if (!_isGameRunning && _lblDockMeta != null) {
                    _lblDockMeta.Text = "支持中途退出后断点续做";
                }
                StylePrimaryActionButtons(false, false, false, true);
                RefreshHomeTelemetryStrip();
                return;
            }

            SetConvertingVisualMode(false);
            double[] idleProg = new double[TotalSteps + 1];
            for (int s = 1; s <= TotalSteps; s++) {
                idleProg[s] = IsStepDone(s) ? 1.0 : 0.0;
            }
            UpdateStepFilamentsUi(idleProg, null);

            int doneCount = CountCompletedSteps();
            if (allDone) {
                _currentProgressPermille = 1000;
                int wave = (_adapter != null && _adapter.Wave > 0) ? _adapter.Wave : 64;
                if (_lblHomeEyebrow != null) _lblHomeEyebrow.Text = string.Format(CultureInfo.InvariantCulture, "8/8 STAGES COMPLETE · PSO v6 WAVE{0} READY", wave);
                if (_lblHomeSubtitle != null) _lblHomeSubtitle.Text = "8/8 阶段全部就绪 · 原生本地执行 · 免手柄键鼠与 Xbox 手柄无缝共存";
                _lblStepStatus.Text = "转译已完成（8/8 步全部就绪），可以直接点击“开始游戏”";
                if (_lblTiming != null) _lblTiming.Text = "8/8 全部就绪";
                if (_lblDockMeta != null) _lblDockMeta.Text = "自动更新仅更新启动器 · 绝不触碰转译目录";
                _btnConvert.Content = "✓ 已完成转译";
                _btnConvert.IsEnabled = false;
                _btnPlay.Content = "▶ 开始游戏";
                UpdateEclipseProgressArc(1000, true);
            } else if (playReady) {
                _currentProgressPermille = ComputeBasePermille(8);
                if (_lblHomeEyebrow != null) _lblHomeEyebrow.Text = "7/8 CORE READY · PSO v6 AUTO-REFRESH ON LAUNCH";
                if (_lblHomeSubtitle != null) _lblHomeSubtitle.Text = "检测到显卡或驱动变更 · 点击“开始游戏”将自动预编译 PSO 后进游戏";
                _lblStepStatus.Text = "检测到显卡或驱动变更：点击“开始游戏”将先自动预编译 PSO 缓存，编完自动进游戏";
                if (_lblTiming != null) _lblTiming.Text = "7/8 已就绪 · 待刷新 PSO";
                if (_lblDockMeta != null) _lblDockMeta.Text = "原件只读 · 支持增量续编 PSO";
                _btnConvert.Content = "更新 PSO";
                _btnConvert.IsEnabled = hwOk && _outputValid && _pathLenOk && _diskOk;
                _btnPlay.Content = "▶ 开始游戏";
                UpdateEclipseProgressArc(_currentProgressPermille, true);
            } else {
                int nextStep = 1;
                while (nextStep <= TotalSteps && IsStepDone(nextStep)) nextStep++;
                _currentProgressPermille = ComputeBasePermille(nextStep);
                if (doneCount > 0) {
                    _btnConvert.Content = "继续转译";
                    if (_lblHomeEyebrow != null) _lblHomeEyebrow.Text = string.Format(CultureInfo.InvariantCulture, "CHECKPOINT DETECTED · {0}/8 COMPLETE", doneCount);
                    if (_lblHomeSubtitle != null) _lblHomeSubtitle.Text = string.Format("已检测到上次断点（已完成 {0}/8 步），点击“继续转译”将从第 {1}/8 步接着做", doneCount, nextStep);
                    _lblStepStatus.Text = string.Format("已检测到上次断点（已完成 {0}/8 步），点击“继续转译”将从第 {1}/8 步接着做", doneCount, nextStep);
                    if (_lblTiming != null) _lblTiming.Text = string.Format("断点续做 · {0}/8 已完成", doneCount);
                    UpdateEclipseProgressArc(_currentProgressPermille, true);
                } else {
                    _btnConvert.Content = "开始转译";
                    if (_lblHomeEyebrow != null) {
                        _lblHomeEyebrow.Text = (_sourceValid && _outputValid && hwOk)
                            ? string.Format(CultureInfo.InvariantCulture, "LOCAL NATIVE BUILD · {0}/{0} VERIFIED · HARDWARE READY", _inputs.Count)
                            : "LOCAL NATIVE BUILD · CHECKING ENVIRONMENT";
                    }
                    if (_lblHomeSubtitle != null) _lblHomeSubtitle.Text = "原生本地转译 · 免手柄键鼠与 Xbox 手柄无缝共存";
                    if (!_outputValid) {
                        _lblStepStatus.Text = "就绪：请先选择游戏转译目录（建议非系统盘 SSD，需 ≥ 320 GB 空间）";
                    } else if (!_sourceValid) {
                        _lblStepStatus.Text = "就绪：请先选择 1.0.2.1 游戏本体位置";
                    } else {
                        _lblStepStatus.Text = "就绪：点击“开始转译”开始本地转换（原件只读，支持断点续做）";
                    }
                    if (_lblTiming != null) _lblTiming.Text = "已用 --:-- · 剩余 --:--";
                    UpdateEclipseProgressArc(0, false);
                }
                if (_lblDockMeta != null) _lblDockMeta.Text = "原件只读 · 绝不触碰 290 GB 转译目录";
                _btnPlay.Content = "开始游戏";
                _btnConvert.IsEnabled = hwOk && _outputValid && _pathLenOk && _diskOk && (_sourceValid || IsCoreStepsDone());
            }

            _btnPlay.IsEnabled = playReady;
            StylePrimaryActionButtons(_btnConvert.IsEnabled, playReady, allDone, false);
            RefreshHomeTelemetryStrip();
        }

        private int ComputeBasePermille(int upToStepExclusive) {
            int sum = 0;
            for (int s = 1; s < upToStepExclusive && s <= TotalSteps; s++) {
                if (IsStepDone(s)) sum += StepWeights[s - 1];
            }
            return Math.Min(1000, Math.Max(0, sum));
        }

        private void RunOnUi(Action act) {
            if (_isClosingOrClosed || act == null) return;
            try {
                if (Dispatcher.CheckAccess()) {
                    act();
                } else {
                    Dispatcher.BeginInvoke(act);
                }
            } catch { }
        }

        private void ShowError(string msg) {
            RunOnUi(delegate {
                if (_isClosingOrClosed) return;
                ShowErrorImmediate(msg);
            });
        }

        private void HideError() {
            RunOnUi(delegate {
                if (_isClosingOrClosed) return;
                HideErrorImmediate();
            });
        }

        private void AppendLog(string line) {
            string stamped = string.Format("[{0}] {1}", DateTime.Now.ToString("HH:mm:ss"), line);
            lock (_logFileLock) {
                if (!_logFileAttached) {
                    if (_startupLogBuffer.Count < 4000) _startupLogBuffer.Add(stamped);
                } else if (!string.IsNullOrEmpty(_launcherLogPath)) {
                    try {
                        File.AppendAllText(_launcherLogPath, stamped + Environment.NewLine, new UTF8Encoding(false));
                    } catch { }
                }
                if (line != null && line.StartsWith("[UPDATE]", StringComparison.Ordinal) && !string.IsNullOrEmpty(_rootDir)) {
                    try {
                        string updDir = Path.Combine(_rootDir, "update");
                        Directory.CreateDirectory(updDir);
                        File.AppendAllText(Path.Combine(updDir, "update.log"), stamped + Environment.NewLine, new UTF8Encoding(false));
                    } catch { }
                }
            }
            RunOnUi(delegate {
                if (_isClosingOrClosed) return;
                _recentLogs.Enqueue(stamped);
                while (_recentLogs.Count > MaxLogBoxLines) _recentLogs.Dequeue();
                RefreshInlineLogPreview();
                RefreshLogTextBoxDisplay();
            });
        }

        private void ResetStepProgress(bool psoOnlyMode) {
            lock (_progressLock) {
                for (int s = 1; s <= TotalSteps; s++) {
                    _stepProgress[s] = (IsStepDone(s) || (psoOnlyMode && s < 8)) ? 1.0 : 0.0;
                    _stepActiveLabel[s] = null;
                }
            }
        }

        private void MarkStepProgressDone(int stepIndex) {
            lock (_progressLock) {
                if (stepIndex >= 1 && stepIndex <= TotalSteps) {
                    _stepProgress[stepIndex] = 1.0;
                    _stepActiveLabel[stepIndex] = null;
                }
            }
            PublishAggregatedProgress(stepIndex, null, 0, 0, true);
        }

        private void SetProgress(int stepIndex, string stepTitle, long subDone, long subTotal, double stepFrac) {
            if (stepFrac < 0.0) stepFrac = 0.0;
            if (stepFrac > 1.0) stepFrac = 1.0;
            lock (_progressLock) {
                if (stepIndex >= 1 && stepIndex <= TotalSteps) {
                    if (stepFrac > _stepProgress[stepIndex]) _stepProgress[stepIndex] = stepFrac;
                    _stepActiveLabel[stepIndex] = stepFrac >= 1.0 ? null : stepTitle;
                }
            }
            PublishAggregatedProgress(stepIndex, stepTitle, subDone, subTotal, stepFrac >= 1.0);
        }

        private void PublishAggregatedProgress(int triggerStep, string triggerTitle, long subDone, long subTotal, bool forceUi) {
            int totalPermille;
            string statusText;
            double[] stepSnap = new double[TotalSteps + 1];
            string[] labelSnap = new string[TotalSteps + 1];
            int doneStages = 0;
            long nowTicks = Environment.TickCount;
            lock (_progressLock) {
                if (!forceUi && (nowTicks - _lastUiProgressTick) >= 0 && (nowTicks - _lastUiProgressTick) < 120) {
                    return;
                }
                _lastUiProgressTick = nowTicks;

                double acc = 0.0;
                var activeLabels = new List<string>();
                for (int s = 1; s <= TotalSteps; s++) {
                    stepSnap[s] = _stepProgress[s];
                    labelSnap[s] = _stepActiveLabel[s];
                    if (_stepProgress[s] >= 0.999) doneStages++;
                    acc += StepWeights[s - 1] * _stepProgress[s];
                    if (!string.IsNullOrEmpty(_stepActiveLabel[s])) {
                        activeLabels.Add(string.Format("第{0}步({1})", s, _stepActiveLabel[s]));
                    }
                }
                totalPermille = Math.Min(1000, (int)Math.Round(acc));
                if (totalPermille < _lastTotalPermille) totalPermille = _lastTotalPermille;
                _lastTotalPermille = totalPermille;

                if (activeLabels.Count > 1) {
                    statusText = "并行转译中：" + string.Join(" + ", activeLabels.ToArray());
                } else if (!string.IsNullOrEmpty(triggerTitle)) {
                    double frac = (triggerStep >= 1 && triggerStep <= TotalSteps) ? _stepProgress[triggerStep] : 0.0;
                    if (subTotal > 0) {
                        statusText = string.Format("第 {0}/{1} 步：{2} {3:N0} / {4:N0} ({5:F1}%)",
                            triggerStep, TotalSteps, triggerTitle, subDone, subTotal, frac * 100.0);
                    } else {
                        statusText = string.Format("第 {0}/{1} 步：{2}", triggerStep, TotalSteps, triggerTitle);
                    }
                } else if (activeLabels.Count == 1) {
                    statusText = "正在执行：" + activeLabels[0];
                } else {
                    statusText = string.Format("已完成进度：{0:F1}%", totalPermille / 10.0);
                }
            }

            TimeSpan elapsed = DateTime.UtcNow - _runStartUtc;
            string etaStr = "计算中…";
            double runFrac = ComputeRunFraction(totalPermille);
            if (runFrac >= 0.005 && elapsed.TotalSeconds >= 2.0) {
                double remSec = elapsed.TotalSeconds * (1.0 - runFrac) / runFrac;
                if (remSec < 0) remSec = 0;
                etaStr = "约 " + FormatDuration(TimeSpan.FromSeconds(remSec));
            }
            string compactTiming = string.Format(CultureInfo.InvariantCulture, "已用 {0} · 剩余 {1}",
                FormatDuration(elapsed), etaStr);
            string fullFooter = string.Format(CultureInfo.InvariantCulture, "{0} · 总进度 {1:F1}% · {2}",
                statusText, totalPermille / 10.0, compactTiming);
            string pctText = string.Format(CultureInfo.InvariantCulture, "{0:F1}%", totalPermille / 10.0);
            string eyebrowText = string.Format(CultureInfo.InvariantCulture,
                "DAG PARALLEL PIPELINE · {0}/{1} COMPLETE · CHECKPOINT PROTECTED", doneStages, TotalSteps);

            RunOnUi(delegate {
                if (_isClosingOrClosed) return;
                _currentProgressPermille = totalPermille;
                if (_lblHomeEyebrow != null) _lblHomeEyebrow.Text = eyebrowText;
                if (_lblConvertingPct != null) _lblConvertingPct.Text = pctText;
                if (_lblStepStatus != null) _lblStepStatus.Text = statusText;
                if (_lblTiming != null) _lblTiming.Text = compactTiming;
                if (_lblLogFooterStatus != null) _lblLogFooterStatus.Text = fullFooter;
                if (_btnConvert != null) _btnConvert.Content = "正在转译 · " + pctText;
                UpdateStepFilamentsUi(stepSnap, labelSnap);
                UpdateEclipseProgressArc(totalPermille, true);
            });
        }

        private int _runInitialPermille;
        private double ComputeRunFraction(int currentPermille) {
            int span = Math.Max(1, 1000 - _runInitialPermille);
            return Math.Max(0.0, Math.Min(1.0, (double)(currentPermille - _runInitialPermille) / span));
        }

        private static string FormatDuration(TimeSpan ts) {
            if (ts.TotalHours >= 1.0) {
                return string.Format("{0:D2}:{1:D2}:{2:D2}", (int)ts.TotalHours, ts.Minutes, ts.Seconds);
            }
            return string.Format("{0:D2}:{1:D2}", ts.Minutes, ts.Seconds);
        }

        private bool TryResolvePsoSourceFiles(string srcDir, out string origShadersRpf, out string origExePath, out string error) {
            origShadersRpf = null;
            origExePath = null;
            error = null;
            if (string.IsNullOrWhiteSpace(srcDir) || !Directory.Exists(srcDir)) {
                error = "更新 PSO v6 缓存需要只读访问 1.0.2.1 原件目录中的 shaders.rpf 与 game_scarlett_master.exe，请先选择有效的游戏本体位置。";
                return false;
            }
            string sRpf = Path.Combine(srcDir, "shaders.rpf");
            string exeBak = Path.Combine(srcDir, "game_scarlett_master.exe.bak");
            string exeOrig = Path.Combine(srcDir, "game_scarlett_master.exe");
            string resolvedExe = !string.IsNullOrEmpty(_resolvedExePath) && File.Exists(_resolvedExePath)
                ? _resolvedExePath
                : (File.Exists(exeBak) ? exeBak : (File.Exists(exeOrig) ? exeOrig : null));
            if (!File.Exists(sRpf) || string.IsNullOrEmpty(resolvedExe)) {
                error = "原件目录缺少 shaders.rpf 或 game_scarlett_master.exe(.bak)，无法执行 PSO v6 预编译，请重新选择 1.0.2.1 游戏本体位置。";
                return false;
            }
            origShadersRpf = sRpf;
            origExePath = resolvedExe;
            return true;
        }

        private void OnConvertClicked(object sender, EventArgs e) {
            if (_busy) return;
            HideError();
            ProbeGpu();
            ProbeRamInfo();
            ValidateOutputFolder();
            if (!IsCoreStepsDone() || !IsStepDone(8)) ValidateSourceFolder();
            bool cpuOk = _cpu != null && _cpu.Parsed && _cpu.Ok;
            if (!_outputValid || !_pathLenOk || _adapter == null || !_adapter.Ok || !cpuOk || !_diskOk || (!IsCoreStepsDone() && !_sourceValid)) {
                RefreshUiState();
                return;
            }
            if (IsCoreStepsDone() && !IsStepDone(8)) {
                string sRpf, sExe, psoSrcErr;
                if (!TryResolvePsoSourceFiles((_txtSource.Text ?? "").Trim(), out sRpf, out sExe, out psoSrcErr)) {
                    ShowError(psoSrcErr);
                    RefreshUiState();
                    return;
                }
            }
            if (!_autoConvert && CountCompletedSteps() == 0 && _outputIsRisky) {
                var confirm = MessageBox.Show(
                    this,
                    string.Format("当前游戏转译目录位于{0}：\n{1}\n\n完整转译将写入约 290 GB 文件，强烈建议先点“浏览…”换到其他空间充足的固态硬盘（例如 E:\\doomsday）。\n\n确定仍要转译到当前目录吗？",
                        _outputRiskReason ?? "系统盘/桌面", _outputDir),
                    "确认转译目录",
                    MessageBoxButton.YesNo,
                    MessageBoxImage.Warning,
                    MessageBoxResult.No);
                if (confirm != MessageBoxResult.Yes) {
                    return;
                }
            }
            StartWorker(false);
        }

        private void OnPlayClicked(object sender, EventArgs e) {
            if (_busy) return;
            HideError();
            ProbeGpu();
            ProbeRamInfo();
            ValidateOutputFolder();
            if (_chkInvertY != null) _mouseInvertY = (_chkInvertY.IsChecked == true);
            SaveLauncherPrefs();
            bool cpuOk = _cpu != null && _cpu.Parsed && _cpu.Ok;
            if (!_outputValid || !_pathLenOk || _adapter == null || !_adapter.Ok || !cpuOk) {
                RefreshUiState();
                return;
            }
            if (!IsCoreStepsDone()) {
                ShowError("核心转译步骤尚未完成（或检测到 CPU 变更需重新生成执行文件），请先点击“转译”/“继续转译”。");
                RefreshUiState();
                return;
            }
            if (!IsStepDone(8)) {
                string sRpf, sExe, psoSrcErr;
                if (!TryResolvePsoSourceFiles((_txtSource.Text ?? "").Trim(), out sRpf, out sExe, out psoSrcErr)) {
                    ShowError(psoSrcErr);
                    RefreshUiState();
                    return;
                }
                _resolvedExePath = sExe;
            }
            StartWorker(true);
        }

        private void StartWorker(bool launchAfterReady) {
            try {
                EnsureOutputDirsReady();
                SaveOutputConfig(_outputDir);
            } catch (Exception ex) {
                ShowError("无法创建或访问游戏转译目录：" + ex.Message);
                return;
            }

            _busy = true;
            _cancelRequested = false;
            _runStartUtc = DateTime.UtcNow;
            int firstPending = 1;
            while (firstPending <= TotalSteps && IsStepDone(firstPending)) firstPending++;
            _runInitialPermille = ComputeBasePermille(firstPending);
            _lastTotalPermille = _runInitialPermille;
            RefreshUiState();

            string srcRaw = (_txtSource.Text ?? "").Trim();
            string srcDir = srcRaw.Length > 0 ? Path.GetFullPath(srcRaw).TrimEnd('\\', '/') : "";
            if (srcDir.Length > 0 && _sourceValid) {
                SaveSourceConfig(srcDir);
            }
            string exePath = _resolvedExePath;

            _workerThread = new Thread(delegate() {
                bool failed = false;
                try {
                    if (!launchAfterReady || !IsStepDone(8)) {
                        RunPipeline(srcDir, exePath, launchAfterReady);
                    }
                    if (!_cancelRequested && launchAfterReady) {
                        LaunchGameAndWait();
                    }
                } catch (OperationCanceledException) {
                    failed = true;
                    AppendLog("用户中断了当前操作，已完成步骤的断点已保留。");
                } catch (Exception ex) {
                    failed = true;
                    AppendLog("ERROR: " + ex.ToString());
                    ShowError(ex.Message);
                } finally {
                    _busy = false;
                    RunOnUi(delegate {
                        RefreshDiskSpace();
                        RefreshUiState();
                        if (_autoExit) {
                            AutoExitCode = failed ? 1 : 0;
                            AppendLog("[AUTO_EXIT] Pipeline finished, exiting with code " + AutoExitCode);
                            this.Close();
                        }
                    });
                }
            });
            _workerThread.IsBackground = true;
            _workerThread.Start();
        }

        private void RecordProfileMetric(ProfileMetric m) {
            lock (_profileLock) {
                _profileMetrics.Add(m);
                try {
                    bool writeHeader = !File.Exists(_profileTsvPath);
                    using (var sw = new StreamWriter(_profileTsvPath, true, new UTF8Encoding(false))) {
                        if (writeHeader) {
                            sw.WriteLine("step\tkind\tname\twall_s\tcpu_user_s\tcpu_kernel_s\tcpu_total_s\tcpu_cores\tread_bytes\twrite_bytes\tread_mb_s\twrite_mb_s\tread_ops\twrite_ops\tpriority");
                        }
                        double w = m.WallSec > 0.0001 ? m.WallSec : 0.0001;
                        double cores = m.CpuTotalSec / w;
                        double rMbS = (m.ReadBytes / (1024.0 * 1024.0)) / w;
                        double wMbS = (m.WriteBytes / (1024.0 * 1024.0)) / w;
                        sw.WriteLine(string.Format(CultureInfo.InvariantCulture,
                            "{0}\t{1}\t{2}\t{3:F3}\t{4:F3}\t{5:F3}\t{6:F3}\t{7:F2}\t{8}\t{9}\t{10:F1}\t{11:F1}\t{12}\t{13}\t{14}",
                            m.Step, m.Kind, m.Name, m.WallSec, m.CpuUserSec, m.CpuKernelSec, m.CpuTotalSec, cores,
                            m.ReadBytes, m.WriteBytes, rMbS, wMbS, m.ReadOps, m.WriteOps, m.Priority));
                    }
                } catch { }
            }
            if (m.Kind != "sha256_file" && m.Kind != "copy_file") {
                double w = m.WallSec > 0.0001 ? m.WallSec : 0.0001;
                AppendLog(string.Format(CultureInfo.InvariantCulture,
                    "[PROFILE] step={0} kind={1} name={2} wall={3:F2}s cpu={4:F2}s(u={5:F2}s,k={6:F2}s,{7:F2}c) read={8:F1}MB({9:F1}MB/s,ops={10}) write={11:F1}MB({12:F1}MB/s,ops={13}) prio={14}",
                    m.Step, m.Kind, m.Name, m.WallSec, m.CpuTotalSec, m.CpuUserSec, m.CpuKernelSec, m.CpuTotalSec / w,
                    m.ReadBytes / (1024.0 * 1024.0), (m.ReadBytes / (1024.0 * 1024.0)) / w, m.ReadOps,
                    m.WriteBytes / (1024.0 * 1024.0), (m.WriteBytes / (1024.0 * 1024.0)) / w, m.WriteOps, m.Priority));
            }
        }

        private void LogPipelineProfileSummary(double totalWallSec) {
            List<ProfileMetric> snap;
            lock (_profileLock) { snap = new List<ProfileMetric>(_profileMetrics); }
            AppendLog("=== [PROFILE SUMMARY] ===");
            for (int step = 1; step <= TotalSteps; step++) {
                double sumToolWall = 0, sumCpuU = 0, sumCpuK = 0;
                ulong sumR = 0, sumW = 0, sumRo = 0, sumWo = 0;
                double stepWall = 0;
                int count = 0;
                foreach (var m in snap) {
                    if (m.Step != step) continue;
                    if (m.Kind == "step_total") {
                        stepWall = m.WallSec;
                    } else if (m.Kind == "tool" || m.Kind == "sha256_file" || m.Kind == "copy_file" || m.Kind == "gzip") {
                        sumToolWall += m.WallSec;
                        sumCpuU += m.CpuUserSec;
                        sumCpuK += m.CpuKernelSec;
                        sumR += m.ReadBytes;
                        sumW += m.WriteBytes;
                        sumRo += m.ReadOps;
                        sumWo += m.WriteOps;
                        count++;
                    }
                }
                if (count > 0 || stepWall > 0) {
                    double w = stepWall > 0.0001 ? stepWall : Math.Max(0.0001, sumToolWall);
                    double cpuTot = sumCpuU + sumCpuK;
                    AppendLog(string.Format(CultureInfo.InvariantCulture,
                        "[PROFILE_STEP] step={0} wall={1:F2}s cpu={2:F2}s(u={3:F2}s,k={4:F2}s,{5:F2}c) read={6:F2}GB({7:F1}MB/s) write={8:F2}GB({9:F1}MB/s) items={10}",
                        step, w, cpuTot, sumCpuU, sumCpuK, cpuTot / w,
                        sumR / (1024.0 * 1024.0 * 1024.0), (sumR / (1024.0 * 1024.0)) / w,
                        sumW / (1024.0 * 1024.0 * 1024.0), (sumW / (1024.0 * 1024.0)) / w, count));
                }
            }
            AppendLog(string.Format(CultureInfo.InvariantCulture,
                "[PROFILE_TOTAL] wall={0:F2}s drive={1} ({2}) prio={3}",
                totalWallSec, _targetDriveKind, _targetDriveDetail, _toolPriority));
        }

        internal static void ResolveBinkHwGate(
            string actualVendor,
            string simVendor,
            int cpuCount,
            out string effectiveVendor,
            out bool allowHw,
            out int hwWorkers,
            out int swWorkers)
        {
            string normActual = string.IsNullOrWhiteSpace(actualVendor) ? "unknown" : actualVendor.Trim();
            effectiveVendor = !string.IsNullOrWhiteSpace(simVendor) ? simVendor.Trim() : normActual;
            // Native D3D12 Video Encoder (ID3D12VideoEncoder + Agility SDK 1.621.0, cascading auto -> MF HW -> MF SW)
            // works across all hardware GPU vendors (NVIDIA NVENC 0x10de, AMD VCN 0x1002, Intel QSV 0x8086).
            // Disable HW only for software/WARP adapters (0x1414), unknown adapters, or explicit test overrides.
            bool isNonHwVendor =
                string.Equals(effectiveVendor, "unknown", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(effectiveVendor, "off", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(effectiveVendor, "none", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(effectiveVendor, "sw", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(effectiveVendor, "warp", StringComparison.OrdinalIgnoreCase) ||
                string.Equals(effectiveVendor, "0x1414", StringComparison.OrdinalIgnoreCase);
            allowHw = !isNonHwVendor;
            // Empirical RX 9070 + NVENC session ceiling: 2 HW workers saturate single & dual HW video engines
            // while keeping VRAM low and avoiding older 3-session GeForce NVENC limits when OBS/ShadowPlay runs.
            hwWorkers = allowHw ? 2 : 0;
            // Empirical mfh264enc.dll scaling: each SW MFT instance spawns ~29 threads / ~780 MB WS and saturates
            // 6-8 logical cores (3 SW workers was slower than 2 SW even on 16-thread CPUs). Cap SW helpers at
            // 1 (<8T), 2 (8-23T), or 3 (>=24T) to eliminate CPU thrashing and RADAR_PRE_LEAK_64 warnings.
            int effCpu = Math.Max(2, cpuCount);
            swWorkers = (effCpu < 8) ? 1 : (effCpu >= 24 ? 3 : 2);
        }

        internal enum Step5WakeState {
            ActiveNeedsWakeIfHybrid = 0,
            ObservedProcessExitedZero = 1,
            ObservedProcessExitedNonZero = 2,
            ToolSucceededNoWakeNeeded = 3,
            FailedOrCanceled = 4,
            WakeSignalPublished = 5,
            WakeSignalPublishFailed = 6,
        }

        internal enum Step5WakeOutcome {
            SkippedNoSignalConfigured = 0,
            SkippedToolAlreadySucceeded = 1,
            SkippedProcessExitedZero = 2,
            SkippedProcessExitedNonZero = 3,
            SkippedFailedOrCanceled = 4,
            Published = 5,
            PublishFailed = 6,
        }

        // Binds Step 5 wake-signal decisions directly to the live Step 5 child OS process handle:
        //   proc.Start() -> AttachLiveProcess(proc) [duplicates OS kernel handle with SYNCHRONIZE|PROCESS_QUERY_LIMITED_INFORMATION]
        //   [OS process exits with real ExitCode -> observable immediately via WaitForSingleObject(h, 0) + GetExitCodeProcess under _lock]
        //   finally before proc.Dispose() -> DetachAndCaptureProcessExit(proc) [latches real ExitCode if exited, closes dup handle]
        //   th5 post-RunTool -> TryMarkToolSucceeded(isCanceled) -> gate.WaitForAll -> TryFinalizeStep5CheckpointStatic
        //
        // Invariants:
        // 1. Coordinator NEVER accesses System.Diagnostics.Process across threads; it queries only its owned OS kernel handle
        //    under _lock (WaitForSingleObject(0) == WAIT_OBJECT_0 + GetExitCodeProcess), avoiding both cross-thread Process races
        //    and STILL_ACTIVE (259) ambiguity.
        // 2. If the Step 5 child process has already exited with rc == 0 (even before stats/logging/registration finishes
        //    or after DetachAndCaptureProcessExit), Coordinator skips wake publication (0 publish calls, 0 cancel, 0 error).
        // 3. If the child process has already exited with rc != 0, Coordinator skips wake publication so the tool's real
        //    non-zero exit error is preserved and never overwritten by a bogus wake-signal IOException.
        // 4. If the child process has not started yet, is still running, or its handle was released before observing exit,
        //    Coordinator NEVER guesses success and proceeds to publish (failing & reaping child tree if publication fails).
        // 5. User cancellation and other-lane first errors retain priority over wake publication.
        internal sealed class Step5SignalState {
            private readonly object _lock = new object();
            private Step5WakeState _state = Step5WakeState.ActiveNeedsWakeIfHybrid;
            private Exception _publishError;
            private Process _attachedOwner;
            private IntPtr _hObservedProc = IntPtr.Zero;
            private bool _hasObservedExit;
            private int _observedExitCode;

            ~Step5SignalState() {
                IntPtr h = _hObservedProc;
                _hObservedProc = IntPtr.Zero;
                if (h != IntPtr.Zero && h != NativeWin32.INVALID_HANDLE_VALUE) {
                    try { NativeWin32.CloseHandle(h); } catch { }
                }
            }

            public Step5WakeState State {
                get { lock (_lock) { return _state; } }
            }

            public bool AttachLiveProcess(Process proc) {
                lock (_lock) {
                    CloseObservedHandleLocked();
                    _attachedOwner = null;
                    _hasObservedExit = false;
                    _observedExitCode = 0;
                    if (proc == null) return false;
                    try {
                        IntPtr srcHandle = proc.Handle;
                        if (srcHandle == IntPtr.Zero || srcHandle == NativeWin32.INVALID_HANDLE_VALUE) {
                            return false;
                        }
                        IntPtr curProc = NativeWin32.GetCurrentProcess();
                        IntPtr dupHandle = IntPtr.Zero;
                        if (NativeWin32.DuplicateHandle(
                            curProc,
                            srcHandle,
                            curProc,
                            out dupHandle,
                            NativeWin32.SYNCHRONIZE | NativeWin32.PROCESS_QUERY_LIMITED_INFORMATION,
                            false,
                            0) && dupHandle != IntPtr.Zero && dupHandle != NativeWin32.INVALID_HANDLE_VALUE) {
                            _attachedOwner = proc;
                            _hObservedProc = dupHandle;
                            return true;
                        }
                    } catch {
                        // Process not started, already disposed, or handle unavailable -> remain unknown, NEVER guess 0.
                    }
                    return false;
                }
            }

            private void CloseObservedHandleLocked() {
                if (_hObservedProc != IntPtr.Zero && _hObservedProc != NativeWin32.INVALID_HANDLE_VALUE) {
                    try { NativeWin32.CloseHandle(_hObservedProc); } catch { }
                }
                _hObservedProc = IntPtr.Zero;
            }

            // Must be called in finally BEFORE proc.Dispose() so the real OS exit code is latched (if the child
            // has already exited) and the duplicated OS handle is closed deterministically with zero handle leaks.
            public bool DetachAndCaptureProcessExit(Process proc) {
                if (proc == null) return false;
                lock (_lock) {
                    if (!ReferenceEquals(_attachedOwner, proc)) return false;
                    int rc;
                    bool captured = TryObserveRealProcessExitLocked(out rc);
                    CloseObservedHandleLocked();
                    _attachedOwner = null;
                    return captured;
                }
            }

            private bool TryObserveRealProcessExitLocked(out int exitCode) {
                if (_hasObservedExit) {
                    exitCode = _observedExitCode;
                    return true;
                }
                if (_hObservedProc != IntPtr.Zero && _hObservedProc != NativeWin32.INVALID_HANDLE_VALUE) {
                    uint waitRes = NativeWin32.WaitForSingleObject(_hObservedProc, 0);
                    if (waitRes == NativeWin32.WAIT_OBJECT_0) {
                        uint rawCode = 0;
                        if (NativeWin32.GetExitCodeProcess(_hObservedProc, out rawCode)) {
                            _observedExitCode = unchecked((int)rawCode);
                            _hasObservedExit = true;
                            exitCode = _observedExitCode;
                            return true;
                        }
                    }
                }
                exitCode = 0;
                return false;
            }

            public bool TryGetObservedExitCode(out int exitCode) {
                lock (_lock) {
                    return TryObserveRealProcessExitLocked(out exitCode);
                }
            }

            public bool TryMarkToolSucceeded(Func<bool> isCanceled) {
                lock (_lock) {
                    if (_state == Step5WakeState.WakeSignalPublishFailed ||
                        _state == Step5WakeState.FailedOrCanceled ||
                        _state == Step5WakeState.ObservedProcessExitedNonZero) {
                        return false;
                    }
                    int observedRc;
                    if (TryObserveRealProcessExitLocked(out observedRc) && observedRc != 0) {
                        _state = Step5WakeState.FailedOrCanceled;
                        return false;
                    }
                    if (isCanceled != null && isCanceled()) {
                        _state = Step5WakeState.FailedOrCanceled;
                        return false;
                    }
                    _state = Step5WakeState.ToolSucceededNoWakeNeeded;
                    return true;
                }
            }

            public void MarkFailedOrCanceled() {
                lock (_lock) {
                    if (_state != Step5WakeState.WakeSignalPublishFailed) {
                        _state = Step5WakeState.FailedOrCanceled;
                    }
                }
            }

            public bool CanPersistSuccessCheckpoint(Func<bool> isCanceled, Func<Exception> getFirstErr) {
                if (isCanceled != null && isCanceled()) return false;
                if (getFirstErr != null && getFirstErr() != null) return false;
                lock (_lock) {
                    return _state == Step5WakeState.ToolSucceededNoWakeNeeded;
                }
            }

            public Step5WakeOutcome TryPublishWakeSignalIfNeeded(
                string effectiveSwFlag,
                Func<bool> isCanceled,
                Func<Exception> getFirstErr,
                Action<string> publishAction,
                out Exception publishError)
            {
                publishError = null;
                lock (_lock) {
                    if (string.IsNullOrEmpty(effectiveSwFlag)) {
                        return Step5WakeOutcome.SkippedNoSignalConfigured;
                    }
                    if (_state == Step5WakeState.WakeSignalPublished) {
                        return Step5WakeOutcome.Published;
                    }
                    if (_state == Step5WakeState.WakeSignalPublishFailed) {
                        publishError = _publishError;
                        return Step5WakeOutcome.PublishFailed;
                    }
                    if (_state == Step5WakeState.ToolSucceededNoWakeNeeded) {
                        return Step5WakeOutcome.SkippedToolAlreadySucceeded;
                    }
                    if (_state == Step5WakeState.FailedOrCanceled) {
                        return Step5WakeOutcome.SkippedFailedOrCanceled;
                    }
                    // Priority: user cancellation or another lane's first error still takes precedence.
                    if ((isCanceled != null && isCanceled()) || (getFirstErr != null && getFirstErr() != null)) {
                        _state = Step5WakeState.FailedOrCanceled;
                        return Step5WakeOutcome.SkippedFailedOrCanceled;
                    }
                    // Authoritative check: has the actual Step 5 child process already exited in the OS?
                    int realExitCode;
                    if (TryObserveRealProcessExitLocked(out realExitCode)) {
                        if (realExitCode == 0) {
                            _state = Step5WakeState.ObservedProcessExitedZero;
                            return Step5WakeOutcome.SkippedProcessExitedZero;
                        } else {
                            _state = Step5WakeState.ObservedProcessExitedNonZero;
                            return Step5WakeOutcome.SkippedProcessExitedNonZero;
                        }
                    }
                    // Process has not started yet, is still running, or exit code is unknown -> must publish.
                    try {
                        Action<string> pub = publishAction ?? PublishSwStartFlagOrFail;
                        pub(effectiveSwFlag);
                        _state = Step5WakeState.WakeSignalPublished;
                        return Step5WakeOutcome.Published;
                    } catch (Exception ex) {
                        _publishError = ex;
                        _state = Step5WakeState.WakeSignalPublishFailed;
                        publishError = ex;
                        return Step5WakeOutcome.PublishFailed;
                    }
                }
            }
        }

        internal static bool TryFinalizeStep5CheckpointStatic(
            Step5SignalState signalState,
            Func<bool> isCanceled,
            Func<Exception> getFirstErr,
            Action persistStep5Done)
        {
            if (signalState != null) {
                if (!signalState.CanPersistSuccessCheckpoint(isCanceled, getFirstErr)) return false;
            } else {
                if (isCanceled != null && isCanceled()) return false;
                if (getFirstErr != null && getFirstErr() != null) return false;
            }
            if (persistStep5Done != null) persistStep5Done();
            return true;
        }

        internal static string ResolveStep5SwStartFlag(int binkHwWorkers, string swStartFlagPath) {
            // Pure-SW mode (binkHwWorkers <= 0) has zero HW workers, so gating SW workers on a disk flag
            // adds an unnecessary wait/deadlock point. Only hybrid HW+SW mode uses --sw-start-flag.
            return (binkHwWorkers > 0 && !string.IsNullOrEmpty(swStartFlagPath)) ? swStartFlagPath : null;
        }

        internal static void PublishSwStartFlagOrFail(string swStartFlagPath) {
            if (string.IsNullOrEmpty(swStartFlagPath)) return;
            if (Directory.Exists(swStartFlagPath)) {
                throw new IOException("无法创建视频软件协同唤醒信号文件（路径被同名目录占用）：" + swStartFlagPath);
            }
            try {
                File.WriteAllText(swStartFlagPath, "go", new UTF8Encoding(false));
            } catch (Exception ex) {
                throw new IOException("无法创建视频软件协同唤醒信号文件（" + swStartFlagPath + "）：" + ex.Message, ex);
            }
            if (!File.Exists(swStartFlagPath)) {
                throw new IOException("视频软件协同唤醒信号文件写入后不存在：" + swStartFlagPath);
            }
        }

        internal static Step5WakeOutcome CoordinateStep5AfterCpuHeavyStatic(
            IList<Thread> cpuHeavyThreads,
            ManualResetEventSlim cpuHeavyDone,
            Thread th5,
            string effectiveSwFlag,
            Func<bool> isCanceled,
            Func<Exception> getFirstErr,
            Action<Exception> recordError,
            Action cancelAndKillChildren,
            Action<string> log,
            Step5SignalState signalState = null,
            Action<string> publishAction = null)
        {
            try {
                if (cpuHeavyThreads != null) {
                    foreach (Thread th in cpuHeavyThreads) {
                        th.Join();
                    }
                }
            } finally {
                // Always unblock pure-SW Step 5 wait (whether CPU-heavy lanes succeeded, failed, or canceled).
                if (cpuHeavyDone != null) {
                    try { cpuHeavyDone.Set(); } catch { }
                }
            }

            Step5WakeOutcome outcome = Step5WakeOutcome.SkippedNoSignalConfigured;
            if (th5 != null) {
                Step5SignalState st = signalState ?? new Step5SignalState();
                if (!string.IsNullOrEmpty(effectiveSwFlag)) {
                    Exception flagEx;
                    outcome = st.TryPublishWakeSignalIfNeeded(effectiveSwFlag, isCanceled, getFirstErr, publishAction, out flagEx);
                    if (outcome == Step5WakeOutcome.Published) {
                        if (log != null) {
                            log("[DAG] CPU/磁盘主转换阶段已结束，已唤醒视频编码 SW 协同线程（HW+SW 全速收尾）");
                        }
                    } else if (outcome == Step5WakeOutcome.SkippedToolAlreadySucceeded || outcome == Step5WakeOutcome.SkippedProcessExitedZero) {
                        if (log != null) {
                            log("[DAG] 第 5 步视频编码子进程已以退出码 0 结束，无需再发布 SW 唤醒信号");
                        }
                    } else if (outcome == Step5WakeOutcome.SkippedProcessExitedNonZero) {
                        if (log != null) {
                            log("[DAG] 第 5 步视频编码子进程已非零退出，跳过唤醒信号以保留工具真实退出错误");
                        }
                    } else if (outcome == Step5WakeOutcome.PublishFailed) {
                        if (log != null) {
                            log("ERROR [DAG] 视频软件协同唤醒信号发布失败：" + (flagEx != null ? flagEx.Message : ""));
                        }
                        if (recordError != null && flagEx != null) recordError(flagEx);
                        if (cancelAndKillChildren != null) cancelAndKillChildren();
                    } else {
                        if ((isCanceled != null && isCanceled()) || (getFirstErr != null && getFirstErr() != null)) {
                            if (cancelAndKillChildren != null) cancelAndKillChildren();
                        }
                    }
                } else if ((isCanceled != null && isCanceled()) || (getFirstErr != null && getFirstErr() != null)) {
                    outcome = Step5WakeOutcome.SkippedFailedOrCanceled;
                    if (cancelAndKillChildren != null) cancelAndKillChildren();
                }

                th5.Join();
            }
            return outcome;
        }

        private void RunPipeline(string srcDir, string exePath, bool psoOnlyMode) {
            var pipeSw = Stopwatch.StartNew();
            lock (_profileLock) { _profileMetrics.Clear(); }
            try { if (File.Exists(_profileTsvPath)) File.Delete(_profileTsvPath); } catch { }
            ResetStepProgress(psoOnlyMode);

            int wave = _adapter.Wave;
            int cpuCount = Math.Max(2, Environment.ProcessorCount);
            if (!string.IsNullOrEmpty(srcDir) && Directory.Exists(srcDir)) {
                NativeWin32.ProbeDriveStorageKind(srcDir, out _sourceDriveKind, out _sourceDriveIsHdd, out _sourceDriveDetail);
            }

            // Adaptive thread & concurrency budgets by storage kind, logical core count, available RAM, and GPU vendor gate
            int verifyThreads = _sourceDriveIsHdd ? 1 : Math.Max(2, Math.Min(3, cpuCount / 4));
            int rpfThreads = _targetDriveIsHdd ? Math.Max(4, Math.Min(12, cpuCount)) : cpuCount;
            int ttpfThreads = _targetDriveIsHdd ? Math.Max(4, Math.Min(12, cpuCount)) : cpuCount;
            int shaderThreads = _targetDriveIsHdd ? cpuCount : Math.Max(4, Math.Min(12, cpuCount));
            ulong sysTotalPhys, sysAvailPhys, sysTotalPf, sysAvailPf;
            NativeWin32.ProbeSystemMemory(out sysTotalPhys, out sysAvailPhys, out sysTotalPf, out sysAvailPf);
            int psoThreads = ComputePsoThreadsStatic(cpuCount, sysAvailPhys);

            string actualVendor = (_adapter != null && !string.IsNullOrEmpty(_adapter.VendorHex)) ? _adapter.VendorHex : "unknown";
            string actualGpuName = (_adapter != null && !string.IsNullOrEmpty(_adapter.Name)) ? _adapter.Name : "unknown";
            string effectiveBinkVendor;
            bool allowHwBink;
            int binkHwWorkers, binkSwWorkers;
            ResolveBinkHwGate(actualVendor, _simBinkVendor, cpuCount, out effectiveBinkVendor, out allowHwBink, out binkHwWorkers, out binkSwWorkers);
            int binkTotalWorkers = binkHwWorkers + binkSwWorkers;

            Directory.CreateDirectory(_assetsDir);
            Directory.CreateDirectory(_embShDir);
            Directory.CreateDirectory(Path.Combine(_buildDir, "temp"));
            Directory.CreateDirectory(Path.Combine(_buildDir, "tools_tmp"));

            AppendLog(string.Format(CultureInfo.InvariantCulture,
                "[PIPELINE] mode={0} cpus={1} avail_phys={2:F2}GiB source={3}({4}) target={5}({6}) threads(verify={7},rpf={8},ttpf={9},shader={10},pso={11},bink={12}hw+{13}sw)",
                _targetDriveIsHdd ? "HDD_SequentialIO_OverlappedCPUGPU" : "NVMe_SSD_ParallelDAG",
                cpuCount, sysAvailPhys / (1024.0 * 1024.0 * 1024.0), _sourceDriveKind, _sourceDriveDetail, _targetDriveKind, _targetDriveDetail,
                verifyThreads, rpfThreads, ttpfThreads, shaderThreads, psoThreads, binkHwWorkers, binkSwWorkers));
            AppendLog(string.Format(CultureInfo.InvariantCulture,
                "[BINK_GATE] gpu_vendor={0} gpu_name='{1}' sim_override='{2}' effective_vendor={3} allow_hw={4} -> hw_workers={5} sw_workers={6} hw_encoder={7} hw_qvs={8} sw_qvs=65",
                actualVendor, actualGpuName, _simBinkVendor ?? "", effectiveBinkVendor, allowHwBink ? 1 : 0,
                binkHwWorkers, binkSwWorkers, allowHwBink ? "auto" : "off", allowHwBink ? "50" : "na"));

            if (!psoOnlyMode) {
                var planParts = new List<string>();
                for (int s = 1; s <= TotalSteps; s++) {
                    planParts.Add(IsStepDone(s) ? ("S" + s + "=跳过") : ("S" + s + "=执行[" + DescribeStepPendingReason(s) + "]"));
                }
                AppendLog("[断点诊断] " + string.Join(" | ", planParts.ToArray()));
            }

            if (psoOnlyMode) {
                ApplyNvidiaDrsIfNeeded();
                if (!IsStepDone(8)) {
                    string origShadersRpf, resolvedExe, psoSrcErr;
                    if (!TryResolvePsoSourceFiles(srcDir, out origShadersRpf, out resolvedExe, out psoSrcErr)) {
                        throw new InvalidOperationException(psoSrcErr);
                    }
                    var sw8 = Stopwatch.StartNew();
                    AppendLog(string.Format("=== [第 8/8 步] 开始预编译 Wave{0} PSO v6 管线缓存 ===", wave));
                    RunStep8PrewarmPso(origShadersRpf, resolvedExe, wave, psoThreads);
                    MarkStepDone(8);
                    MarkStepProgressDone(8);
                    RecordProfileMetric(new ProfileMetric { Step = 8, Kind = "step_total", Name = "step8_pso", WallSec = sw8.Elapsed.TotalSeconds, Priority = _toolPriority.ToString() });
                    AppendLog(string.Format("=== [第 8/8 步] 完成，耗时 {0:F1}s ===", sw8.Elapsed.TotalSeconds));
                } else {
                    AppendLog("[第 8/8 步] PSO v6 缓存已就绪，跳过");
                }
                LogPipelineProfileSummary(pipeSw.Elapsed.TotalSeconds);
                return;
            }

            bool step1Done = IsStepDone(1);
            bool step2Done = IsStepDone(2);
            bool step3Done = IsStepDone(3);
            bool step4Done = IsStepDone(4);
            bool step5Done = IsStepDone(5);
            bool step6Done = IsStepDone(6);
            bool step7Done = IsStepDone(7);
            bool step8Done = IsStepDone(8);

            var gate = new VerifiedGate();
            _activeGate = gate;
            if (step1Done) {
                gate.MarkAllDone();
                AppendLog("[第 1/8 步] 已完成，跳过（断点续做）");
            }

            string swStartFlag = Path.Combine(_buildDir, "tools_tmp", "bink_sw_go.flag");
            string effectiveSwFlag = ResolveStep5SwStartFlag(binkHwWorkers, swStartFlag);
            if (!string.IsNullOrEmpty(effectiveSwFlag) && File.Exists(effectiveSwFlag)) {
                File.Delete(effectiveSwFlag);
            }

            object errLock = new object();
            Exception firstErr = null;
            Func<Exception> getFirstErr = delegate {
                lock (errLock) { return firstErr; }
            };
            Action<Exception> recordError = delegate(Exception ex) {
                if (ex == null) return;
                lock (errLock) {
                    if (firstErr == null && !(ex is OperationCanceledException)) {
                        firstErr = ex;
                    }
                }
                if (!(ex is OperationCanceledException)) {
                    gate.MarkFailed(ex);
                    _cancelRequested = true;
                    KillActiveChild();
                }
            };
            Func<bool> isCanceled = delegate { return _cancelRequested; };

            var step6ShadersCooked = new ManualResetEventSlim(step6Done);
            var step8OnHddDone = new ManualResetEventSlim(!_targetDriveIsHdd || step8Done);
            var cpuHeavyDone = new ManualResetEventSlim(false);
            var threads = new List<Thread>();
            var cpuHeavyThreads = new List<Thread>();

            // Lane 1: Step 1 (Parallel SHA-NI input verification, unlocking downstream tasks per-file via @@VERIFIED)
            if (!step1Done) {
                var th1 = new Thread(delegate() {
                    try {
                        var sw1 = Stopwatch.StartNew();
                        AppendLog(string.Format("=== [第 1/8 步] 开始并行核对 88 项原版文件 SHA-256（SHA-NI，{0} 线程） ===", verifyThreads));
                        RunStep1VerifySha256Fast(srcDir, exePath, verifyThreads, gate);
                        MarkStepDone(1);
                        gate.MarkAllDone();
                        MarkStepProgressDone(1);
                        RecordProfileMetric(new ProfileMetric { Step = 1, Kind = "step_total", Name = "step1_sha256", WallSec = sw1.Elapsed.TotalSeconds, Priority = _toolPriority.ToString() });
                        AppendLog(string.Format("=== [第 1/8 步] 完成，耗时 {0:F1}s ===", sw1.Elapsed.TotalSeconds));
                    } catch (Exception ex) {
                        recordError(ex);
                    }
                });
                th1.IsBackground = true;
                th1.Name = "DAG-Step1-Verify";
                threads.Add(th1);
                cpuHeavyThreads.Add(th1);
                th1.Start();
            }

            // Lane 2: Step 6 (Shader compiler + cook-shaders G6PR + Sh#1/Sh#2) -> Step 7 (PE relinker embeds Sh#1/Sh#2 + DLL sync + DRS) [-> Step 8 on HDD]
            var th67 = new Thread(delegate() {
                try {
                    if (!step6Done) {
                        gate.WaitFor("game_scarlett_master.exe.bak", isCanceled);
                        gate.WaitFor("shaders.rpf", isCanceled);
                        var sw6 = Stopwatch.StartNew();
                        AppendLog(string.Format("=== [第 6/8 步] 开始编译 Wave{0} 着色器并烘焙 G6PR shaders.rpf + 内嵌 Sh#1/Sh#2（{1} 线程） ===", wave, shaderThreads));
                        RunStep6CompileAndCookShaders(srcDir, exePath, wave, shaderThreads);
                        // If Step 2 was previously cached (so Step 2 won't run build-signature-manifest), refresh signatures now for updated shaders.rpf
                        if (step2Done) {
                            string sigArgs = string.Format("--exe {0} build-signature-manifest {1} {2}",
                                Quote(exePath), Quote(_assetsDir), Quote(Path.Combine(_assetsDir, "pc_rpf9_signatures.tsv")));
                            RunTool(6, "build-signature-manifest:shaders", "rpf9_cooker.exe", sigArgs, null);
                        }
                        step6ShadersCooked.Set();
                        RecordProfileMetric(new ProfileMetric { Step = 6, Kind = "step_total", Name = "step6_shaders", WallSec = sw6.Elapsed.TotalSeconds, Priority = _toolPriority.ToString() });
                        AppendLog(string.Format("=== [第 6/8 步] 执行完成，耗时 {0:F1}s ===", sw6.Elapsed.TotalSeconds));
                    } else {
                        step6ShadersCooked.Set();
                        AppendLog("[第 6/8 步] 已完成，跳过（断点续做）");
                    }

                    // Re-check Step 7 after Step 6 completes because Step 7 token binds embedded_sh0/1 hashes
                    bool needStep7 = !step7Done || !IsStepDone(7);
                    if (needStep7) {
                        gate.WaitFor("game_scarlett_master.exe.bak", isCanceled);
                        var sw7 = Stopwatch.StartNew();
                        AppendLog("=== [第 7/8 步] 开始生成 PC 原生执行文件（嵌入 Sh#1/Sh#2）、同步运行库与驱动配置 ===");
                        RunStep7RelinkAndDrs(exePath);
                        RecordProfileMetric(new ProfileMetric { Step = 7, Kind = "step_total", Name = "step7_relink", WallSec = sw7.Elapsed.TotalSeconds, Priority = _toolPriority.ToString() });
                        AppendLog(string.Format("=== [第 7/8 步] 执行完成，耗时 {0:F1}s ===", sw7.Elapsed.TotalSeconds));
                    } else {
                        AppendLog("[第 7/8 步] 已完成，跳过（断点续做）");
                    }

                    if (_targetDriveIsHdd) {
                        bool needStep8Hdd = !step8Done || !IsStepDone(8);
                        if (needStep8Hdd) {
                            var sw8 = Stopwatch.StartNew();
                            AppendLog(string.Format("=== [第 8/8 步] 开始预编译 Wave{0} PSO v6 管线缓存（{1} 线程，与 HDD 写盘重叠） ===", wave, psoThreads));
                            RunStep8PrewarmPso(Path.Combine(srcDir, "shaders.rpf"), exePath, wave, psoThreads);
                            RecordProfileMetric(new ProfileMetric { Step = 8, Kind = "step_total", Name = "step8_pso", WallSec = sw8.Elapsed.TotalSeconds, Priority = _toolPriority.ToString() });
                            AppendLog(string.Format("=== [第 8/8 步] 执行完成，耗时 {0:F1}s ===", sw8.Elapsed.TotalSeconds));
                        } else {
                            AppendLog("[第 8/8 步] PSO v6 缓存已就绪，跳过");
                        }
                        step8OnHddDone.Set();
                    }

                    // Only persist step6/7/8.done after Step 1 verifies ALL 88 inputs
                    gate.WaitForAll(isCanceled);
                    if (!step6Done) { MarkStepDone(6); MarkStepProgressDone(6); }
                    if (needStep7) { MarkStepDone(7); MarkStepProgressDone(7); }
                    if (_targetDriveIsHdd && (!step8Done || !IsStepDone(8))) { MarkStepDone(8); MarkStepProgressDone(8); step8Done = true; }
                } catch (Exception ex) {
                    step6ShadersCooked.Set();
                    step8OnHddDone.Set();
                    recordError(ex);
                }
            });
            th67.IsBackground = true;
            th67.Name = "DAG-Step67";
            threads.Add(th67);
            cpuHeavyThreads.Add(th67);
            th67.Start();

            // Lane 3: Step 5 (Movies — --scan-dir recursive top+nested RPF9 KB2 scan + Adaptive Hybrid HW VCN / SW MFT)
            Thread th5 = null;
            Step5SignalState step5SignalState = null;
            if (!step5Done) {
                step5SignalState = new Step5SignalState();
                th5 = new Thread(delegate() {
                    try {
                        gate.WaitFor("game_scarlett_master.exe.bak", isCanceled);
                        gate.WaitFor("Bink2Scarlett.dll", isCanceled);
                        // --scan-dir reads all .rpf files in srcDir; wait until every RPF in inputs.csv is verified first
                        foreach (var it in _inputs) {
                            if (it.RelPath.EndsWith(".rpf", StringComparison.OrdinalIgnoreCase)) {
                                gate.WaitFor(it.RelPath, isCanceled);
                            }
                        }
                        if (_targetDriveIsHdd) {
                            while (!step8OnHddDone.Wait(250)) {
                                CheckCanceled();
                            }
                        } else if (string.IsNullOrEmpty(effectiveSwFlag)) {
                            // Pure-SW mode on NVMe/SSD: wait on in-process cpuHeavyDone (no disk flag needed)
                            // so SW video workers don't contend with shader/RPF/TTPF lanes and cannot deadlock on flag I/O.
                            while (!cpuHeavyDone.Wait(100)) {
                                CheckCanceled();
                            }
                        }
                        CheckCanceled();
                        var sw5 = Stopwatch.StartNew();
                        if (binkHwWorkers > 0) {
                            AppendLog(string.Format("=== [第 5/8 步] 开始全盘扫描并转换游戏视频（--scan-dir，D3D12 硬件编码混合模式 [自动回退 MF HW/SW]：{0} HW + {1} SW，待 CPU/磁盘阶段完成后唤醒低优先级 SW） ===", binkHwWorkers, binkSwWorkers));
                        } else {
                            AppendLog(string.Format("=== [第 5/8 步] 开始全盘扫描并转换游戏视频（--scan-dir，MF H.264 纯软件模式：{0} SW，qvs=65，无需磁盘唤醒信号） ===", binkSwWorkers));
                        }
                        RunStep5CookMoviesHybrid(srcDir, exePath, binkTotalWorkers, binkHwWorkers, effectiveSwFlag, step5SignalState);
                        // Immediately record that bink_cooker exited 0 so Coordinator skips unnecessary wake-signal
                        // publication even while this thread is still waiting on gate.WaitForAll or persisting step5.done.
                        if (!step5SignalState.TryMarkToolSucceeded(isCanceled)) {
                            throw new OperationCanceledException();
                        }
                        gate.WaitForAll(isCanceled);
                        if (!TryFinalizeStep5CheckpointStatic(step5SignalState, isCanceled, getFirstErr, delegate {
                            MarkStepDone(5);
                        })) {
                            throw new OperationCanceledException();
                        }
                        MarkStepProgressDone(5);
                        RecordProfileMetric(new ProfileMetric { Step = 5, Kind = "step_total", Name = "step5_movies", WallSec = sw5.Elapsed.TotalSeconds, Priority = _toolPriority.ToString() });
                        AppendLog(string.Format("=== [第 5/8 步] 完成，耗时 {0:F1}s ===", sw5.Elapsed.TotalSeconds));
                    } catch (Exception ex) {
                        step5SignalState.MarkFailedOrCanceled();
                        recordError(ex);
                    }
                });
                th5.IsBackground = true;
                th5.Name = "DAG-Step5-Movies";
                threads.Add(th5);
                th5.Start();
            } else {
                AppendLog("[第 5/8 步] 已完成，跳过（断点续做）");
            }

            // Lane 4 (+ optional Lane 4b parallel copy on NVMe): Step 2 (RPF9 + Copies + Sig) + Step 4 (G6RG Fused/Sep + Sig) + Step 3 (cook-all-ttpf)
            if (!step2Done || !step3Done || !step4Done) {
                var thAssets = new Thread(delegate() {
                    try {
                        RunHeavyAssetLane(srcDir, exePath, rpfThreads, ttpfThreads, step2Done, step3Done, step4Done, gate, step6ShadersCooked, isCanceled, recordError);
                    } catch (Exception ex) {
                        recordError(ex);
                    }
                });
                thAssets.IsBackground = true;
                thAssets.Name = "DAG-Assets-234";
                threads.Add(thAssets);
                cpuHeavyThreads.Add(thAssets);
                thAssets.Start();
            } else {
                AppendLog("[第 2/8 步] 已完成，跳过（断点续做）");
                AppendLog("[第 3/8 步] 已完成，跳过（断点续做）");
                AppendLog("[第 4/8 步] 已完成，跳过（断点续做）");
            }

            try {
                // Wait for all CPU/disk-heavy lanes (Steps 1, 2, 3, 4, 6, 7) to finish, then wake Step 5 SW workers
                // (or unblock pure-SW Step 5 via in-process cpuHeavyDone). Any signal-publish failure propagates as
                // firstErr, cancels, kills active child trees, joins th5 in bounded time, and blocks step5.done.
                CoordinateStep5AfterCpuHeavyStatic(
                    cpuHeavyThreads,
                    cpuHeavyDone,
                    th5,
                    effectiveSwFlag,
                    isCanceled,
                    getFirstErr,
                    recordError,
                    KillActiveChild,
                    AppendLog,
                    step5SignalState,
                    null);

                Exception finalErr = getFirstErr();
                if (finalErr != null) {
                    throw new InvalidOperationException(finalErr.Message, finalErr);
                }
                CheckCanceled();

                // On NVMe/SSD, run Step 8 cleanly after Step 5 & Step 6/7 (zero concurrent GPU VCN + D3D12 PSO)
                if (!_targetDriveIsHdd) {
                    if (!step8Done || !IsStepDone(8)) {
                        var sw8 = Stopwatch.StartNew();
                        AppendLog(string.Format("=== [第 8/8 步] 开始预编译 Wave{0} PSO v6 管线缓存（{1} 线程） ===", wave, psoThreads));
                        RunStep8PrewarmPso(Path.Combine(srcDir, "shaders.rpf"), exePath, wave, psoThreads);
                        MarkStepDone(8);
                        MarkStepProgressDone(8);
                        RecordProfileMetric(new ProfileMetric { Step = 8, Kind = "step_total", Name = "step8_pso", WallSec = sw8.Elapsed.TotalSeconds, Priority = _toolPriority.ToString() });
                        AppendLog(string.Format("=== [第 8/8 步] 完成，耗时 {0:F1}s ===", sw8.Elapsed.TotalSeconds));
                    } else {
                        AppendLog("[第 8/8 步] PSO v6 缓存已就绪，跳过");
                    }
                }
            } finally {
                _activeGate = null;
                step6ShadersCooked.Dispose();
                step8OnHddDone.Dispose();
                cpuHeavyDone.Dispose();
                try { if (!string.IsNullOrEmpty(effectiveSwFlag) && File.Exists(effectiveSwFlag)) File.Delete(effectiveSwFlag); } catch { }
            }

            LogPipelineProfileSummary(pipeSw.Elapsed.TotalSeconds);
        }

        private void RunStep1VerifySha256Fast(string srcDir, string exePath, int threads, VerifiedGate gate) {
            string partialPath = Path.Combine(_checkpointDir, "step1_verified.tsv");
            long totalMb = 0;
            foreach (var it in _inputs) totalMb += it.Bytes / (1024L * 1024L);
            SetProgress(1, "校验原版文件 SHA-256", 0, Math.Max(1, totalMb), 0.0);

            string args = string.Format("verify-inputs {0} {1} --exe-path {2} --checkpoint-tsv {3} --threads {4}",
                Quote(_inputsCsvPath), Quote(srcDir), Quote(exePath), Quote(partialPath), threads);
            RunToolEx(1, "verify-inputs", "rpf9_cooker.exe", args, delegate(string step, long d, long t) {
                if (step == "verify" && t > 0) {
                    SetProgress(1, "校验原版文件 SHA-256", d / (1024L * 1024L), t / (1024L * 1024L), (double)d / t);
                }
            }, delegate(string line) {
                if (line != null && line.StartsWith("@@VERIFIED ", StringComparison.Ordinal)) {
                    string rel = line.Substring("@@VERIFIED ".Length).Trim();
                    gate.MarkVerified(rel);
                }
            });
            SetProgress(1, "校验原版文件 SHA-256", Math.Max(1, totalMb), Math.Max(1, totalMb), 1.0);
        }

        private void RunHeavyAssetLane(
            string srcDir,
            string exePath,
            int rpfThreads,
            int ttpfThreads,
            bool step2Done,
            bool step3Done,
            bool step4Done,
            VerifiedGate gate,
            ManualResetEventSlim step6ShadersCooked,
            Func<bool> isCanceled,
            Action<Exception> recordError)
        {
            var cookSet = new HashSet<string>(CookRpfs, StringComparer.OrdinalIgnoreCase);
            var geomSet = new HashSet<string>(GeomRpfs, StringComparer.OrdinalIgnoreCase);
            var sizeMap = new Dictionary<string, long>(StringComparer.OrdinalIgnoreCase);
            var copyTasks = new List<InputEntry>();
            var ttpfEntries = new List<InputEntry>();
            foreach (var it in _inputs) {
                sizeMap[it.RelPath] = Math.Max(1L, it.Bytes);
                string low = it.RelPath.ToLowerInvariant();
                if (low.EndsWith(".ttpf")) {
                    ttpfEntries.Add(it);
                } else if (!low.EndsWith(".dll") && !low.EndsWith(".bak")
                    && !string.Equals(low, "shaders.rpf", StringComparison.Ordinal)
                    && !cookSet.Contains(it.RelPath)) {
                    // Note: shaders.rpf is cooked offline in Step 6 (G6PR + R2-03 SGD2 im), never copied raw.
                    copyTasks.Add(it);
                }
            }

            // Small-to-large order so small RPFs cook immediately while Step 1 finishes verifying levels.rpf (73.4 GB)
            string[] rpfOrder = new string[] {
                "textures.rpf",
                "pack/story000_restofworld/story000_restofworld.rpf",
                "data.rpf",
                "pack/shared_minigame000/shared_minigame000.rpf",
                "pack/core_restofworld/core_restofworld.rpf",
                "pack/story000/story000.rpf",
                "levels.rpf"
            };

            long step2TotalW = 0;
            foreach (string r in rpfOrder) {
                long sz;
                step2TotalW += (sizeMap.TryGetValue(r, out sz) ? sz : 1024L) * 4L;
            }
            foreach (var it in copyTasks) step2TotalW += Math.Max(1L, it.Bytes);
            if (step2TotalW <= 0) step2TotalW = 1;

            long step4TotalW = 0;
            foreach (string g in GeomRpfs) {
                long sz;
                step4TotalW += sizeMap.TryGetValue(g, out sz) ? sz : 1024L;
            }
            if (step4TotalW <= 0) step4TotalW = 1;

            long step2DoneW = 0;
            long step4DoneW = 0;
            object wLock = new object();

            string geomDir = Path.Combine(_assetsDir, "pc_rt_geom");
            Directory.CreateDirectory(geomDir);

            var sw2 = Stopwatch.StartNew();
            var sw4 = Stopwatch.StartNew();
            bool needStep2 = !step2Done;
            bool needStep4 = !step4Done;

            if (needStep2) AppendLog("=== [第 2/8 步] 开始转换 RPF9 归档与复制基础文件（与 Step 4 几何侧车单遍融合） ===");
            else AppendLog("[第 2/8 步] 已完成，跳过（断点续做）");
            if (needStep4) AppendLog("=== [第 4/8 步] 开始生成光追几何侧车（G6RG，共享 RPF 单遍融合） ===");
            else AppendLog("[第 4/8 步] 已完成，跳过（断点续做）");

            // On NVMe/SSD, overlap the 20 static copies (59.5 GB) with RPF9 cooking using 2 concurrent copy workers
            var copyThreads = new List<Thread>();
            int nextCopyIdx = -1;
            Action copyWorkerBody = delegate() {
                try {
                    while (true) {
                        CheckCanceled();
                        int ci = Interlocked.Increment(ref nextCopyIdx);
                        if (ci >= copyTasks.Count) break;
                        var it = copyTasks[ci];
                        gate.WaitFor(it.RelPath, isCanceled);
                        string src = Path.Combine(srcDir, it.RelPath.Replace('/', '\\'));
                        string dst = Path.Combine(_assetsDir, it.RelPath.Replace('/', '\\'));
                        Directory.CreateDirectory(Path.GetDirectoryName(dst));
                        long itemW = Math.Max(1L, it.Bytes);
                        if (File.Exists(dst) && new FileInfo(dst).Length == it.Bytes) {
                            long nw;
                            lock (wLock) { step2DoneW += itemW; nw = step2DoneW; }
                            SetProgress(2, "复制基础文件", ci + 1, copyTasks.Count, (double)nw / step2TotalW);
                            continue;
                        }
                        string tmp = dst + ".copy_tmp";
                        if (File.Exists(tmp)) File.Delete(tmp);
                        var cpSw = Stopwatch.StartNew();
                        long tC0, tE0, tK0, tU0, tC1, tE1, tK1, tU1;
                        IntPtr curTh = NativeWin32.GetCurrentThread();
                        NativeWin32.GetThreadTimes(curTh, out tC0, out tE0, out tK0, out tU0);
                        long lastReported = 0;
                        CopyFileWithProgress(src, tmp, delegate(long copied) {
                            long delta = copied - lastReported;
                            if (delta > 0) {
                                lastReported = copied;
                                long nw;
                                lock (wLock) { step2DoneW += delta; nw = step2DoneW; }
                                SetProgress(2, "复制基础文件（" + Path.GetFileName(it.RelPath) + "）", ci + 1, copyTasks.Count, (double)nw / step2TotalW);
                            }
                        });
                        NativeWin32.GetThreadTimes(curTh, out tC1, out tE1, out tK1, out tU1);
                        if (File.Exists(dst)) File.Delete(dst);
                        File.Move(tmp, dst);
                        long rem = itemW - lastReported;
                        if (rem > 0) {
                            long nw;
                            lock (wLock) { step2DoneW += rem; nw = step2DoneW; }
                            SetProgress(2, "复制基础文件", ci + 1, copyTasks.Count, (double)nw / step2TotalW);
                        }
                        ulong cBytes = (ulong)Math.Max(0L, it.Bytes);
                        ulong cOps = (ulong)((Math.Max(1L, it.Bytes) + (8 * 1024 * 1024 - 1)) / (8 * 1024 * 1024));
                        RecordProfileMetric(new ProfileMetric {
                            Step = 2,
                            Kind = "copy_file",
                            Name = it.RelPath,
                            WallSec = cpSw.Elapsed.TotalSeconds,
                            CpuUserSec = Math.Max(0, tU1 - tU0) / 1e7,
                            CpuKernelSec = Math.Max(0, tK1 - tK0) / 1e7,
                            ReadBytes = cBytes,
                            WriteBytes = cBytes,
                            ReadOps = cOps,
                            WriteOps = cOps,
                            Priority = "Normal"
                        });
                    }
                } catch (Exception ex) {
                    recordError(ex);
                }
            };

            if (needStep2 && !_targetDriveIsHdd && copyTasks.Count > 0) {
                for (int k = 0; k < 2; k++) {
                    var cth = new Thread(new ThreadStart(copyWorkerBody));
                    cth.IsBackground = true;
                    cth.Name = "DAG-Copy-" + k;
                    copyThreads.Add(cth);
                    cth.Start();
                }
            }

            // Cook all 7 RPF9 archives (fusing G6RG on shared RPFs; on SSD->HDD keep levels.rpf separate to avoid dual-stream HDD seeks)
            string step2Token = GetStepToken(2);
            string step4Token = GetStepToken(4);
            if (needStep2 || needStep4) {
                for (int i = 0; i < rpfOrder.Length; i++) {
                    CheckCanceled();
                    string rel = rpfOrder[i];
                    bool hasGeom = geomSet.Contains(rel);
                    long sz;
                    if (!sizeMap.TryGetValue(rel, out sz)) sz = 1024L;
                    long rpfW = sz * 4L;
                    string src = Path.Combine(srcDir, rel.Replace('/', '\\'));
                    string dstRpf = Path.Combine(_assetsDir, rel.Replace('/', '\\'));
                    Directory.CreateDirectory(Path.GetDirectoryName(dstRpf));
                    string rpfMarker = Path.Combine(_checkpointDir, "rpf_" + SafeKey(rel) + ".done");
                    bool rpfDone = !needStep2 || (IsMarkerTokenMatch(rpfMarker, step2Token) && File.Exists(dstRpf) && new FileInfo(dstRpf).Length > 0);

                    string outGeomName = Path.ChangeExtension(Path.GetFileName(rel), ".g6rg");
                    string dstGeom = Path.Combine(geomDir, outGeomName);
                    string geomMarker = Path.Combine(_checkpointDir, "geom_" + SafeKey(rel) + ".done");
                    bool geomDone = !hasGeom || !needStep4 || (IsMarkerTokenMatch(geomMarker, step4Token) && File.Exists(dstGeom) && new FileInfo(dstGeom).Length > 64);

                    if (rpfDone && geomDone) {
                        if (needStep2) {
                            long nw;
                            lock (wLock) { step2DoneW += rpfW; nw = step2DoneW; }
                            SetProgress(2, "转换游戏主包（RPF9）", i + 1, rpfOrder.Length, (double)nw / step2TotalW);
                        }
                        if (hasGeom && needStep4) {
                            long ng;
                            lock (wLock) { step4DoneW += sz; ng = step4DoneW; }
                            SetProgress(4, "生成光追几何数据（G6RG）", i + 1, GeomRpfs.Length, (double)ng / step4TotalW);
                        }
                        continue;
                    }

                    // Strictly verify this RPF9 archive before reading it!
                    gate.WaitFor("game_scarlett_master.exe.bak", isCanceled);
                    gate.WaitFor(rel, isCanceled);

                    // On HDD target with SSD source, separate levels.rpf (76 GB + 44 GB) so HDD writes 1 pure sequential stream at a time
                    bool allowFused = hasGeom && !rpfDone && !geomDone &&
                        !(_targetDriveIsHdd && !_sourceDriveIsHdd && string.Equals(rel, "levels.rpf", StringComparison.OrdinalIgnoreCase));

                    if (allowFused) {
                        string rpfTmp = dstRpf + ".pc_tmp";
                        string geomTmp = dstGeom + ".pc_tmp";
                        if (File.Exists(rpfTmp)) File.Delete(rpfTmp);
                        if (File.Exists(geomTmp)) File.Delete(geomTmp);
                        long base2, base4;
                        lock (wLock) { base2 = step2DoneW; base4 = step4DoneW; }
                        int idxCopy = i;
                        string args = string.Format("--exe {0} cook-file {1} {2} --level 2 --threads {3} --geom-dst {4} --top-key {5} --geom-level 1",
                            Quote(exePath), Quote(src), Quote(rpfTmp), rpfThreads, Quote(geomTmp), Quote(rel));
                        RunTool(2, "cook-fused:" + rel, "rpf9_cooker.exe", args, delegate(string step, long d, long t) {
                            if (step == "rpf" && t > 0) {
                                double sub = (double)d / t;
                                long cur2, cur4;
                                lock (wLock) {
                                    cur2 = base2 + (long)(rpfW * sub);
                                    cur4 = base4 + (long)(sz * sub);
                                }
                                SetProgress(2, "融合转换（" + Path.GetFileName(rel) + "）", idxCopy + 1, rpfOrder.Length, (double)cur2 / step2TotalW);
                                SetProgress(4, "融合几何（" + outGeomName + "）", idxCopy + 1, GeomRpfs.Length, (double)cur4 / step4TotalW);
                            }
                        });
                        if (File.Exists(dstRpf)) File.Delete(dstRpf);
                        File.Move(rpfTmp, dstRpf);
                        File.WriteAllText(rpfMarker, step2Token, new UTF8Encoding(false));
                        if (File.Exists(dstGeom)) File.Delete(dstGeom);
                        File.Move(geomTmp, dstGeom);
                        File.WriteAllText(geomMarker, step4Token, new UTF8Encoding(false));
                        lock (wLock) { step2DoneW += rpfW; step4DoneW += sz; }
                    } else {
                        if (!rpfDone) {
                            string rpfTmp = dstRpf + ".pc_tmp";
                            if (File.Exists(rpfTmp)) File.Delete(rpfTmp);
                            long base2;
                            lock (wLock) { base2 = step2DoneW; }
                            int idxCopy = i;
                            string args = string.Format("--exe {0} cook-file {1} {2} --level 2 --threads {3}",
                                Quote(exePath), Quote(src), Quote(rpfTmp), rpfThreads);
                            RunTool(2, "cook-file:" + rel, "rpf9_cooker.exe", args, delegate(string step, long d, long t) {
                                if (step == "rpf" && t > 0) {
                                    double sub = (double)d / t;
                                    SetProgress(2, "转换游戏主包（" + Path.GetFileName(rel) + "）", idxCopy + 1, rpfOrder.Length, (base2 + rpfW * sub) / step2TotalW);
                                }
                            });
                            if (File.Exists(dstRpf)) File.Delete(dstRpf);
                            File.Move(rpfTmp, dstRpf);
                            File.WriteAllText(rpfMarker, step2Token, new UTF8Encoding(false));
                            lock (wLock) { step2DoneW += rpfW; }
                        } else if (needStep2) {
                            lock (wLock) { step2DoneW += rpfW; }
                        }
                        if (hasGeom && !geomDone) {
                            string geomTmp = dstGeom + ".pc_tmp";
                            if (File.Exists(geomTmp)) File.Delete(geomTmp);
                            long base4;
                            lock (wLock) { base4 = step4DoneW; }
                            int idxCopy = i;
                            string args = string.Format("--exe {0} cook-geom-sidecar {1} --top-key {2} --assets-rpf {3} --dst {4} --threads {5}",
                                Quote(exePath), Quote(src), Quote(rel), Quote(dstRpf), Quote(geomTmp), rpfThreads);
                            RunTool(4, "cook-geom:" + rel, "rpf9_cooker.exe", args, delegate(string step, long d, long t) {
                                if (step == "geom" && t > 0) {
                                    double sub = (double)d / t;
                                    SetProgress(4, "生成光追几何数据（" + outGeomName + "）", idxCopy + 1, GeomRpfs.Length, (base4 + sz * sub) / step4TotalW);
                                }
                            });
                            if (File.Exists(dstGeom)) File.Delete(dstGeom);
                            File.Move(geomTmp, dstGeom);
                            File.WriteAllText(geomMarker, step4Token, new UTF8Encoding(false));
                            lock (wLock) { step4DoneW += sz; }
                        } else if (hasGeom && needStep4) {
                            lock (wLock) { step4DoneW += sz; }
                        }
                    }
                }

                // Standalone packs.g6rg (packs.rpf is unmodified copy, read directly from verified source)
                if (needStep4) {
                    string relP = "packs.rpf";
                    long szP;
                    if (!sizeMap.TryGetValue(relP, out szP)) szP = 1024L;
                    string srcP = Path.Combine(srcDir, relP);
                    string dstP = Path.Combine(geomDir, "packs.g6rg");
                    string markerP = Path.Combine(_checkpointDir, "geom_" + SafeKey(relP) + ".done");
                    if (!(IsMarkerTokenMatch(markerP, step4Token) && File.Exists(dstP) && new FileInfo(dstP).Length > 64)) {
                        gate.WaitFor("game_scarlett_master.exe.bak", isCanceled);
                        gate.WaitFor(relP, isCanceled);
                        string tmpP = dstP + ".pc_tmp";
                        if (File.Exists(tmpP)) File.Delete(tmpP);
                        long base4;
                        lock (wLock) { base4 = step4DoneW; }
                        string args = string.Format("--exe {0} cook-geom-sidecar {1} --top-key {2} --dst {3} --threads {4}",
                            Quote(exePath), Quote(srcP), Quote(relP), Quote(tmpP), rpfThreads);
                        RunTool(4, "cook-geom:" + relP, "rpf9_cooker.exe", args, delegate(string step, long d, long t) {
                            if (step == "geom" && t > 0) {
                                double sub = (double)d / t;
                                SetProgress(4, "生成光追几何数据（packs.g6rg）", GeomRpfs.Length, GeomRpfs.Length, (base4 + szP * sub) / step4TotalW);
                            }
                        });
                        if (File.Exists(dstP)) File.Delete(dstP);
                        File.Move(tmpP, dstP);
                        File.WriteAllText(markerP, step4Token, new UTF8Encoding(false));
                    }
                    lock (wLock) { step4DoneW += szP; }
                }

                // Finish static copies: on HDD run sequentially here; on NVMe wait for the 2 parallel copy workers
                if (needStep2) {
                    if (_targetDriveIsHdd) {
                        copyWorkerBody();
                        CheckCanceled();
                    } else {
                        foreach (Thread cth in copyThreads) cth.Join();
                        CheckCanceled();
                    }

                    // Wait for Step 6 cooked assets\shaders.rpf (G6PR) so pc_rpf9_signatures.tsv covers it too
                    while (!step6ShadersCooked.Wait(250)) {
                        CheckCanceled();
                    }
                    CheckCanceled();

                    // Step 2 signature manifest
                    SetProgress(2, "生成 RPF9 签名校验清单", 1, 1, 0.99);
                    string sigArgs = string.Format("--exe {0} build-signature-manifest {1} {2}",
                        Quote(exePath), Quote(_assetsDir), Quote(Path.Combine(_assetsDir, "pc_rpf9_signatures.tsv")));
                    RunTool(2, "build-signature-manifest", "rpf9_cooker.exe", sigArgs, null);
                    sw2.Stop();
                    gate.WaitForAll(isCanceled);
                    MarkStepDone(2);
                    MarkStepProgressDone(2);
                    RecordProfileMetric(new ProfileMetric { Step = 2, Kind = "step_total", Name = "step2_rpf9", WallSec = sw2.Elapsed.TotalSeconds, Priority = _toolPriority.ToString() });
                    AppendLog(string.Format("=== [第 2/8 步] 完成，耗时 {0:F1}s ===", sw2.Elapsed.TotalSeconds));
                }

                // Step 4 geometry SHA-NI signature manifest (on NVMe run now; on HDD run right after Step 3 or here — both pure sequential!)
                if (needStep4) {
                    SetProgress(4, "生成光追几何签名清单（SHA-NI）", GeomRpfs.Length, GeomRpfs.Length, 0.96);
                    string gSigArgs = string.Format("--exe {0} build-geom-signature-manifest {1} {2}",
                        Quote(exePath), Quote(geomDir), Quote(Path.Combine(_assetsDir, "pc_rt_geom_signatures.tsv")));
                    RunTool(4, "build-geom-signature-manifest", "rpf9_cooker.exe", gSigArgs, null);
                    sw4.Stop();
                    gate.WaitForAll(isCanceled);
                    MarkStepDone(4);
                    MarkStepProgressDone(4);
                    RecordProfileMetric(new ProfileMetric { Step = 4, Kind = "step_total", Name = "step4_geom", WallSec = sw4.Elapsed.TotalSeconds, Priority = _toolPriority.ToString() });
                    AppendLog(string.Format("=== [第 4/8 步] 完成，耗时 {0:F1}s ===", sw4.Elapsed.TotalSeconds));
                }
            }

            // Step 3: Cook all 57 TTPF texture databases in a single persistent-pool process
            if (!step3Done) {
                foreach (var it in ttpfEntries) {
                    gate.WaitFor(it.RelPath, isCanceled);
                }
                var sw3 = Stopwatch.StartNew();
                AppendLog(string.Format("=== [第 3/8 步] 开始单进程流式转换 57 个 TTPF 贴图库（{0} 线程） ===", ttpfThreads));
                RunStep3CookTtpfsFast(srcDir, exePath, ttpfThreads);
                gate.WaitForAll(isCanceled);
                string step3VerifyErr;
                if (!CheckStep3OutputsCompleteStatic(
                    GetExpectedTtpfRelPathsStatic(_inputs),
                    _assetsDir,
                    _checkpointDir,
                    GetStepToken(3),
                    out step3VerifyErr)) {
                    throw new InvalidOperationException("第 3 步贴图库转换后校验未通过，拒绝写入 step3.done：" + step3VerifyErr);
                }
                MarkStepDone(3);
                MarkStepProgressDone(3);
                RecordProfileMetric(new ProfileMetric { Step = 3, Kind = "step_total", Name = "step3_ttpf", WallSec = sw3.Elapsed.TotalSeconds, Priority = _toolPriority.ToString() });
                AppendLog(string.Format("=== [第 3/8 步] 完成，耗时 {0:F1}s ===", sw3.Elapsed.TotalSeconds));
            } else {
                AppendLog("[第 3/8 步] 已完成，跳过（断点续做）");
            }
        }

        private void RunStep3CookTtpfsFast(string srcDir, string exePath, int threads) {
            long totalMb = 0;
            foreach (var it in _inputs) {
                if (it.RelPath.EndsWith(".ttpf", StringComparison.OrdinalIgnoreCase)) {
                    totalMb += it.Bytes / (1024L * 1024L);
                }
            }
            SetProgress(3, "转换贴图库（TTPF）", 0, Math.Max(1, totalMb), 0.0);
            string args = string.Format("--exe {0} cook-all-ttpf {1} {2} --level 1 --threads {3} --checkpoint-dir {4} --checkpoint-token {5}",
                Quote(exePath), Quote(srcDir), Quote(_assetsDir), threads, Quote(_checkpointDir), Quote(GetStepToken(3)));
            RunTool(3, "cook-all-ttpf", "rpf9_cooker.exe", args, delegate(string step, long d, long t) {
                if (step == "ttpf" && t > 0) {
                    SetProgress(3, "转换贴图库（TTPF）", d / (1024L * 1024L), t / (1024L * 1024L), (double)d / t);
                }
            });
            SetProgress(3, "转换贴图库（TTPF）", Math.Max(1, totalMb), Math.Max(1, totalMb), 1.0);
        }

        internal static string BuildStep5BinkArgs(
            string exePath,
            string srcDir,
            string moviesOut,
            string toolsTmpDir,
            int totalWorkers,
            int hwWorkers,
            string swStartFlag)
        {
            string args;
            if (hwWorkers > 0) {
                args = string.Format(CultureInfo.InvariantCulture,
                    "--exe {0} --movies-rpf {1} --scan-dir {2} --bink-dll {3} cook --out-dir {4} --tmp-dir {5} --workers {6} --hw-encoder auto --hw-workers {7} --hw-quality-vs-speed 50 --quality-vs-speed 65 --mft-threads 2 --sw-below-normal",
                    Quote(exePath),
                    Quote(Path.Combine(srcDir, "movies.rpf")),
                    Quote(srcDir),
                    Quote(Path.Combine(srcDir, "Bink2Scarlett.dll")),
                    Quote(moviesOut),
                    Quote(toolsTmpDir),
                    totalWorkers,
                    hwWorkers);
            } else {
                args = string.Format(CultureInfo.InvariantCulture,
                    "--exe {0} --movies-rpf {1} --scan-dir {2} --bink-dll {3} cook --out-dir {4} --tmp-dir {5} --workers {6} --hw-encoder off --hw-workers 0 --quality-vs-speed 65 --mft-threads 2",
                    Quote(exePath),
                    Quote(Path.Combine(srcDir, "movies.rpf")),
                    Quote(srcDir),
                    Quote(Path.Combine(srcDir, "Bink2Scarlett.dll")),
                    Quote(moviesOut),
                    Quote(toolsTmpDir),
                    totalWorkers);
            }
            if (!string.IsNullOrEmpty(swStartFlag)) {
                args += " --sw-start-flag " + Quote(swStartFlag);
            }
            return args;
        }

        private void RunStep5CookMoviesHybrid(string srcDir, string exePath, int totalWorkers, int hwWorkers, string swStartFlag, Step5SignalState signalState) {
            string moviesOut = Path.Combine(_assetsDir, "movies_pc");
            Directory.CreateDirectory(moviesOut);
            long lastTotal = 789;
            string statusTitle = hwWorkers > 0 ? "转换游戏视频（D3D12 硬件编码 HW+SW）" : "转换游戏视频（MF H.264 软件编码）";
            SetProgress(5, statusTitle, 0, lastTotal, 0.0);
            string args = BuildStep5BinkArgs(exePath, srcDir, moviesOut, Path.Combine(_buildDir, "tools_tmp"), totalWorkers, hwWorkers, swStartFlag);
            RunToolEx(5, "bink_cooker:cook", "bink_cooker.exe", args, null, null, null, signalState, delegate(string step, long d, long t, long wd, long wt) {
                if (step == "movies" && t > 0) {
                    lastTotal = t;
                    double frac = (wt > 0) ? ((double)wd / wt) : ((double)d / t);
                    SetProgress(5, statusTitle, d, t, frac);
                }
            });
            SetProgress(5, statusTitle, lastTotal, lastTotal, 1.0);
        }

        internal static string BuildStep6ShaderCompilerArgs(
            string origShadersRpf,
            string exePath,
            int wave,
            string dxilDll,
            int threads,
            string failReport,
            string outPak)
        {
            return string.Format(CultureInfo.InvariantCulture,
                "--shaders-rpf {0} --exe {1} --host-max-wave {2} --dxil-dll {3} --threads {4} --failure-report {5} --max-failures 0 --out {6}",
                Quote(origShadersRpf), Quote(exePath), wave, Quote(dxilDll), threads, Quote(failReport), Quote(outPak));
        }

        internal static string BuildStep6CookShadersArgs(
            string exePath,
            string origShadersRpf,
            string dxilPak,
            string manifestGz,
            string outRpf,
            string outSh0,
            string outSh1)
        {
            return string.Format(CultureInfo.InvariantCulture,
                "--exe {0} cook-shaders --orig-shaders-rpf {1} --dxil-pak {2} --manifest {3} --out-rpf {4} --out-sh0 {5} --out-sh1 {6}",
                Quote(exePath), Quote(origShadersRpf), Quote(dxilPak), Quote(manifestGz), Quote(outRpf), Quote(outSh0), Quote(outSh1));
        }

        internal static string BuildStep6VerifyShadersArgs(string exePath, string cookedRpf) {
            return string.Format(CultureInfo.InvariantCulture,
                "--exe {0} verify-shaders {1}", Quote(exePath), Quote(cookedRpf));
        }

        internal static void VerifyAndPublishCookedShadersStatic(
            string exePath,
            string tmpShadersRpf,
            string tmpSh0,
            string tmpSh1,
            string dstShadersRpf,
            string dstSh0,
            string dstSh1,
            Action<string> runVerifyWithArgs)
        {
            string verifyArgs = BuildStep6VerifyShadersArgs(exePath, tmpShadersRpf);
            runVerifyWithArgs(verifyArgs);

            if (File.Exists(dstSh0)) File.Delete(dstSh0);
            File.Move(tmpSh0, dstSh0);
            if (File.Exists(dstSh1)) File.Delete(dstSh1);
            File.Move(tmpSh1, dstSh1);
            if (File.Exists(dstShadersRpf)) File.Delete(dstShadersRpf);
            File.Move(tmpShadersRpf, dstShadersRpf);
        }

        private void RunStep6CompileAndCookShaders(string srcDir, string exePath, int wave, int threads) {
            string manGz = GetPsoManifestArchivePath();
            if (!File.Exists(manGz)) {
                throw new InvalidOperationException("缺少 PSO 清单文件 scripts\\gfx_pso_manifest.tsv.gz，请重新解压测试包。");
            }
            string origShadersRpf = Path.Combine(srcDir, "shaders.rpf");
            string toolsTmp = Path.Combine(_buildDir, "tools_tmp");
            Directory.CreateDirectory(toolsTmp);
            Directory.CreateDirectory(_embShDir);

            string tmpPak = Path.Combine(toolsTmp, string.Format("shaders.w{0}.dxil.pak.pc_tmp", wave));
            if (File.Exists(tmpPak)) File.Delete(tmpPak);
            string dxilDll = Path.Combine(_toolsDir, "dxil.dll");
            long lastTotal = 25899;
            SetProgress(6, string.Format("着色器编译（Wave{0}）", wave), 0, lastTotal, 0.0);

            string failReport = Path.Combine(_buildDir, "shader_failures.tsv");
            string compileArgs = BuildStep6ShaderCompilerArgs(origShadersRpf, exePath, wave, dxilDll, threads, failReport, tmpPak);
            RunTool(6, "shader_compiler", "shader_compiler.exe", compileArgs, delegate(string step, long d, long t) {
                if (step == "shaders" && t > 0) {
                    lastTotal = t;
                    SetProgress(6, string.Format("着色器编译（Wave{0}）", wave), d, t, 0.78 * d / t);
                }
            });

            string dstShadersRpf = Path.Combine(_assetsDir, "shaders.rpf");
            string tmpShadersRpf = dstShadersRpf + ".pc_tmp";
            string dstSh0 = Path.Combine(_embShDir, "embedded_sh0_w64.bin");
            string dstSh1 = Path.Combine(_embShDir, "embedded_sh1_w64.bin");
            string tmpSh0 = dstSh0 + ".pc_tmp";
            string tmpSh1 = dstSh1 + ".pc_tmp";
            if (File.Exists(tmpShadersRpf)) File.Delete(tmpShadersRpf);
            if (File.Exists(tmpSh0)) File.Delete(tmpSh0);
            if (File.Exists(tmpSh1)) File.Delete(tmpSh1);

            SetProgress(6, "烘焙 G6PR shaders.rpf 与内嵌 Sh#1/Sh#2", lastTotal, lastTotal, 0.82);
            string cookArgs = BuildStep6CookShadersArgs(exePath, origShadersRpf, tmpPak, manGz, tmpShadersRpf, tmpSh0, tmpSh1);
            RunTool(6, "rpf9_cooker:cook-shaders", "rpf9_cooker.exe", cookArgs, null);

            SetProgress(6, "校验已烘焙 G6PR shaders.rpf", lastTotal, lastTotal, 0.94);
            VerifyAndPublishCookedShadersStatic(
                exePath,
                tmpShadersRpf,
                tmpSh0,
                tmpSh1,
                dstShadersRpf,
                dstSh0,
                dstSh1,
                delegate(string verifyArgs) {
                    RunTool(6, "rpf9_cooker:verify-shaders", "rpf9_cooker.exe", verifyArgs, null);
                });
            try { if (File.Exists(tmpPak)) File.Delete(tmpPak); } catch { }

            lock (_tokenLock) { _fileHashCache.Clear(); }
            SetProgress(6, string.Format("着色器编译与 G6PR 烘焙（Wave{0}）", wave), lastTotal, lastTotal, 1.0);
        }

        internal static string BuildStep7RelinkArgs(string exePath, string outExe, string cpuProfile) {
            return string.Format(CultureInfo.InvariantCulture,
                "--src {0} --dst {1} --cpu-profile {2}", Quote(exePath), Quote(outExe), cpuProfile);
        }

        private void RunStep7RelinkAndDrs(string exePath) {
            string sh0 = Path.Combine(_embShDir, "embedded_sh0_w64.bin");
            string sh1 = Path.Combine(_embShDir, "embedded_sh1_w64.bin");
            if (!File.Exists(sh0) || !File.Exists(sh1)) {
                throw new InvalidOperationException("缺少第 6 步生成的内嵌着色器 embedded_sh0_w64.bin / embedded_sh1_w64.bin，请重新执行第 6 步。");
            }
            string cpuProf = GetCpuProfile();
            string profLabel = (_cpu != null && _cpu.Parsed) ? _cpu.ProfileLabel : cpuProf;
            AppendLog(string.Format("第 7/8 步：按本机 CPUID 功能位生成执行文件 -> {0} (--cpu-profile {1}, sig={2}, emb_dir={3})",
                profLabel, cpuProf, GetCpuSig(), _embShDir));
            SetProgress(7, "生成 PC 原生执行文件（" + profLabel + "）", 0, 2, 0.0);
            string dstExe = Path.Combine(_assetsDir, "doomsday.exe");
            string tmpExe = dstExe + ".pc_tmp";
            if (File.Exists(tmpExe)) File.Delete(tmpExe);
            var extraEnv = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            extraEnv["GTA6_EMB_SH_DIR"] = _embShDir;
            RunToolEx(7, "pe_relinker", "pe_relinker.exe", BuildStep7RelinkArgs(exePath, tmpExe, cpuProf), null, null, extraEnv);
            if (File.Exists(dstExe)) File.Delete(dstExe);
            File.Move(tmpExe, dstExe);
            SyncRuntimeDllsToOutputAssets();
            SetProgress(7, "配置显卡驱动参数", 1, 2, 0.5);

            ApplyNvidiaDrsIfNeeded();
            SetProgress(7, "生成 PC 原生执行文件与驱动配置", 2, 2, 1.0);
        }

        private void ApplyNvidiaDrsIfNeeded() {
            string nvapiPath = Path.Combine(Environment.SystemDirectory, "nvapi64.dll");
            if (!File.Exists(nvapiPath) || (_adapter != null && !_adapter.IsNvidia)) {
                AppendLog("NVAPI unavailable or non-NVIDIA GPU: profile not applicable");
                return;
            }
            AppendLog("检测到 NVIDIA 显卡与 nvapi64.dll，正在写入并读回 doomsday.exe 专属 DRS 配置 (0x001ABC0F = 0x80000000)...");
            try {
                NvProfile.Apply(delegate(string s) { AppendLog(s); });
                return;
            } catch (Exception ex) {
                AppendLog("非管理员模式写入 NVAPI DRS 失败 (" + ex.Message + ")，尝试仅对此步骤请求管理员权限…");
                if (IsAdministrator()) {
                    throw new InvalidOperationException("NVIDIA 驱动配置 (0x001ABC0F) 写入失败：" + ex.Message);
                }
            }

            // Request UAC elevation ONLY for the NVIDIA DRS profile write step
            string resFile = Path.Combine(_buildDir, "nv_drs_result.txt");
            if (File.Exists(resFile)) File.Delete(resFile);
            try {
                var psi = new ProcessStartInfo();
                psi.FileName = Process.GetCurrentProcess().MainModule.FileName;
                psi.Arguments = "--apply-nv-profile " + Quote(resFile);
                psi.Verb = "runas";
                psi.UseShellExecute = true;
                using (var p = Process.Start(psi)) {
                    p.WaitForExit();
                    string errMsg = null;
                    bool ok = false;
                    if (File.Exists(resFile)) {
                        foreach (string ln in File.ReadAllLines(resFile, Encoding.UTF8)) {
                            if (ln == "@@NV_OK") ok = true;
                            else if (ln.StartsWith("@@NV_ERR=", StringComparison.Ordinal)) errMsg = ln.Substring("@@NV_ERR=".Length);
                            else AppendLog(ln);
                        }
                    }
                    if (!ok || p.ExitCode != 0) {
                        throw new InvalidOperationException("NVIDIA 驱动配置 (0x001ABC0F) 提权写入失败：" + (errMsg ?? ("退出码 " + p.ExitCode)));
                    }
                }
            } catch (Win32Exception wex) {
                if (wex.NativeErrorCode == 1223) {
                    throw new InvalidOperationException("已取消管理员权限授权，无法写入 NVIDIA 驱动配置 (0x001ABC0F)。请重新点击并允许提权。");
                }
                throw new InvalidOperationException("启动提权进程失败：" + wex.Message);
            }
        }

        private static bool IsAdministrator() {
            try {
                using (var id = WindowsIdentity.GetCurrent()) {
                    return new WindowsPrincipal(id).IsInRole(WindowsBuiltInRole.Administrator);
                }
            } catch {
                return false;
            }
        }

        /// Shared diagnostic & D3D12 environment applied IDENTICALLY to both Step 8 real-exe PSO prewarm
        /// (`assets\doomsday.exe --prewarm-pso`) and formal gameplay (`assets\doomsday.exe`), eliminating
        /// device/diagnostic config drift between prewarm and gameplay.
        /// In prewarm mode (`forPrewarm == true`), gameplay-only features (F9 user mark, stutter log,
        /// manifest recorder, display mode, KBM) stay explicitly disabled and untouched.
        internal static void ApplyGameDiagEnvStatic(
            Action<string, string> setEnv,
            string assetsDir,
            string buildDir,
            bool forPrewarm,
            string displayMode,
            double mouseSensDegPerCount,
            bool mouseInvertY,
            string sessionDir)
        {
            if (setEnv == null) return;
            setEnv("GTA6_ASSETS_DIR", assetsDir ?? "");
            setEnv("GTA6_BUILD_DIR", buildDir ?? "");
            setEnv("GTA6_D3D12_DEBUG", "0");
            setEnv("GTA6_CRASH_LOG", "1");
            setEnv("GTA6_MINIDUMP", "1");
            setEnv("GTA6_DRED", "0");
            setEnv("GTA6_DIAG_HANG", "0");
            setEnv("GTA6_DIAG_SYNC_RING", "0");
            setEnv("GTA6_TDR_WAIT_MS", "0");
            setEnv("GTA6_LOG_PSO_COMPILE", "1");
            if (forPrewarm) {
                setEnv("GTA6_RECORD_PSO_MANIFEST", "0");
                setEnv("GTA6_STUTTER_LOG", "0");
                setEnv("GTA6_USER_MARK", "0");
            } else {
                ApplyDisplayLaunchEnvStatic(setEnv, displayMode);
                ApplyKbmLaunchEnvStatic(setEnv, mouseSensDegPerCount, mouseInvertY);
                setEnv("GTA6_RECORD_PSO_MANIFEST", "1");
                setEnv("GTA6_STUTTER_LOG", "1");
                setEnv("GTA6_STUTTER_MS", "50");
                setEnv("GTA6_USER_MARK", "1");
                if (!string.IsNullOrEmpty(sessionDir)) {
                    setEnv("GTA6_USER_MARK_DIR", sessionDir);
                }
            }
        }

        internal static int ComputePsoThreadsStatic(int cpuCount, ulong availPhysBytes) {
            int baseMax = Math.Max(4, Math.Min(12, Math.Max(2, cpuCount)));
            const ulong GiB = 1024UL * 1024UL * 1024UL;
            if (availPhysBytes == 0) return Math.Min(baseMax, 6);
            if (availPhysBytes < 6UL * GiB) return Math.Min(baseMax, 2);
            if (availPhysBytes < 10UL * GiB) return Math.Min(baseMax, 4);
            if (availPhysBytes < 14UL * GiB) return Math.Min(baseMax, 6);
            return baseMax;
        }

        internal static string BuildStep8PsoArgs(
            string assetsDir,
            string cookedShadersRpf,
            string origShadersRpf,
            string exePath,
            string embDir,
            int wave,
            string manifestGz,
            string cachePath,
            string psoLog,
            int threads,
            bool fresh)
        {
            return string.Format(CultureInfo.InvariantCulture,
                "--prewarm-pso --assets-dir {0} --cooked-shaders-rpf {1} --orig-shaders-rpf {2} --exe {3} --emb-dir {4} --wave {5} --manifest {6} --cache {7} --log {8} --threads {9}{10}",
                Quote(assetsDir),
                Quote(cookedShadersRpf),
                Quote(origShadersRpf),
                Quote(exePath),
                Quote(embDir),
                wave,
                Quote(manifestGz),
                Quote(cachePath),
                Quote(psoLog),
                threads,
                fresh ? " --fresh" : "");
        }

        internal static string BuildStep8SelfcheckArgs(
            string assetsDir,
            string cookedShadersRpf,
            string origShadersRpf,
            string exePath,
            string embDir,
            int wave,
            string manifestGz,
            string cachePath,
            string selfcheckLog,
            int samplesPerKind)
        {
            int samples = Math.Max(1, Math.Min(200, samplesPerKind));
            return string.Format(CultureInfo.InvariantCulture,
                "--prewarm-selfcheck --assets-dir {0} --cooked-shaders-rpf {1} --orig-shaders-rpf {2} --exe {3} --emb-dir {4} --wave {5} --manifest {6} --cache {7} --log {8} --selfcheck-samples {9}",
                Quote(assetsDir),
                Quote(cookedShadersRpf),
                Quote(origShadersRpf),
                Quote(exePath),
                Quote(embDir),
                wave,
                Quote(manifestGz),
                Quote(cachePath),
                Quote(selfcheckLog),
                samples);
        }

        private void RunInGamePrewarmSelfcheck(string gameExe, string arguments, string psoLogPath, string selfcheckLogPath) {
            CheckCanceled();
            AppendLog(">> [in-game prewarm standalone selfcheck] " + gameExe + " " + arguments);

            var psi = new ProcessStartInfo();
            psi.FileName = gameExe;
            psi.Arguments = arguments;
            psi.WorkingDirectory = _assetsDir;
            psi.UseShellExecute = false;
            psi.CreateNoWindow = true;
            psi.RedirectStandardOutput = true;
            psi.RedirectStandardError = true;
            psi.StandardOutputEncoding = Encoding.UTF8;
            psi.StandardErrorEncoding = Encoding.UTF8;
            ApplyGameDiagEnvStatic(
                delegate(string k, string v) { psi.EnvironmentVariables[k] = v; },
                _assetsDir,
                _buildDir,
                true,
                null,
                _mouseSensDegPerCount,
                _mouseInvertY,
                null);

            var summaryLines = new List<string>();
            TrackedProcessRunResult runRes = RunTrackedProcessWithLifecycleStatic(
                psi,
                _procLock,
                _activeJobs,
                _activeChildren,
                delegate { return _cancelRequested; },
                KillActiveChild,
                _toolPriority,
                delegate(string line) {
                    if (!line.StartsWith("@@PROGRESS ", StringComparison.Ordinal)) {
                        AppendLog("[SELFCHECK] " + line);
                        if (line.StartsWith("PREWARM_SELFCHECK", StringComparison.Ordinal) ||
                            line.StartsWith("PREWARM_ENV_ALIGNMENT", StringComparison.Ordinal) ||
                            line.StartsWith("PREWARM_CLEAN_TEARDOWN", StringComparison.Ordinal)) {
                            summaryLines.Add(line);
                        }
                    }
                },
                delegate(string line) {
                    AppendLog("[SELFCHECK-ERR] " + line);
                },
                null,
                null);

            RecordProfileMetric(new ProfileMetric {
                Step = 8,
                Kind = "tool",
                Name = "doomsday:prewarm-selfcheck",
                WallSec = runRes.WallSec,
                CpuUserSec = runRes.CpuUserSec,
                CpuKernelSec = runRes.CpuKernelSec,
                ReadBytes = runRes.ReadBytes,
                WriteBytes = runRes.WriteBytes,
                ReadOps = runRes.ReadOps,
                WriteOps = runRes.WriteOps,
                Priority = _toolPriority.ToString()
            });

            CheckCanceled();
            try {
                if (summaryLines.Count > 0 && !string.IsNullOrEmpty(psoLogPath)) {
                    var sb = new StringBuilder();
                    sb.AppendLine();
                    sb.AppendLine("=== STANDALONE SELFCHECK (CHILD PROCESS) ===");
                    foreach (string s in summaryLines) sb.AppendLine(s);
                    File.AppendAllText(psoLogPath, sb.ToString(), new UTF8Encoding(false));
                }
            } catch { }

            if (runRes.ExitCode != 0) {
                AppendLog(string.Format(CultureInfo.InvariantCulture,
                    "WARN: 独立进程 PSO 跨进程自检返回非零退出码 0x{0:X8}（详情见 {1}；不阻断已完成缓存）",
                    unchecked((uint)runRes.ExitCode), selfcheckLogPath));
            } else {
                AppendLog(string.Format(CultureInfo.InvariantCulture,
                    "独立进程 PSO 跨进程自检完成，耗时 {0:F1}s（详情已写入 pso_prewarm.log 与 pso_selfcheck_standalone.log）",
                    runRes.WallSec));
            }
        }

        private void RunInGamePrewarm(string gameExe, string arguments, Action<string, long, long> onProgress) {
            CheckCanceled();
            AppendLog(">> [in-game prewarm] " + gameExe + " " + arguments);

            var psi = new ProcessStartInfo();
            psi.FileName = gameExe;
            psi.Arguments = arguments;
            psi.WorkingDirectory = _assetsDir;
            psi.UseShellExecute = false;
            psi.CreateNoWindow = true;
            psi.RedirectStandardOutput = true;
            psi.RedirectStandardError = true;
            psi.StandardOutputEncoding = Encoding.UTF8;
            psi.StandardErrorEncoding = Encoding.UTF8;
            ApplyGameDiagEnvStatic(
                delegate(string k, string v) { psi.EnvironmentVariables[k] = v; },
                _assetsDir,
                _buildDir,
                true,
                null,
                _mouseSensDegPerCount,
                _mouseInvertY,
                null);

            string firstErrorLine = null;
            string lastErrorLine = null;
            TrackedProcessRunResult runRes = RunTrackedProcessWithLifecycleStatic(
                psi,
                _procLock,
                _activeJobs,
                _activeChildren,
                delegate { return _cancelRequested; },
                KillActiveChild,
                _toolPriority,
                delegate(string line) {
                    if (line.StartsWith("@@PROGRESS ", StringComparison.Ordinal)) {
                        if (onProgress != null) ParseProgressLine(line, onProgress);
                    } else {
                        AppendLog(line);
                        if (line.IndexOf("ERROR", StringComparison.OrdinalIgnoreCase) >= 0 ||
                            line.IndexOf("FATAL", StringComparison.OrdinalIgnoreCase) >= 0) {
                            if (firstErrorLine == null) firstErrorLine = line.Trim();
                            lastErrorLine = line.Trim();
                        }
                    }
                },
                delegate(string line) {
                    AppendLog("[ERR] " + line);
                    string trimmed = line.Trim();
                    if (trimmed.Length > 0) {
                        if (firstErrorLine == null) firstErrorLine = trimmed;
                        lastErrorLine = trimmed;
                    }
                },
                null,
                null);

            RecordProfileMetric(new ProfileMetric {
                Step = 8,
                Kind = "tool",
                Name = "doomsday:prewarm-pso",
                WallSec = runRes.WallSec,
                CpuUserSec = runRes.CpuUserSec,
                CpuKernelSec = runRes.CpuKernelSec,
                ReadBytes = runRes.ReadBytes,
                WriteBytes = runRes.WriteBytes,
                ReadOps = runRes.ReadOps,
                WriteOps = runRes.WriteOps,
                Priority = _toolPriority.ToString()
            });

            CheckCanceled();
            if (runRes.ExitCode != 0) {
                string reason = !string.IsNullOrEmpty(firstErrorLine) ? firstErrorLine : lastErrorLine;
                string extra = string.IsNullOrEmpty(reason) ? "" : ("\n原因：" + reason);
                throw new InvalidOperationException(string.Format(
                    "游戏进程内 PSO v6 预编译失败（退出码 0x{0:X8}）。{1}", unchecked((uint)runRes.ExitCode), extra));
            }
        }

        private void RunStep8PrewarmPso(string origShadersRpf, string exePath, int wave, int threads) {
            SyncRuntimeDllsToOutputAssets();
            string gameExe = Path.Combine(_assetsDir, "doomsday.exe");
            if (!File.Exists(gameExe)) {
                throw new InvalidOperationException("未找到 assets\\doomsday.exe，请先完成第 7 步生成原生执行文件。");
            }
            string manGz = GetPsoManifestArchivePath();
            if (!File.Exists(manGz)) {
                throw new InvalidOperationException("缺少 PSO 清单文件 scripts\\gfx_pso_manifest.tsv.gz，请重新解压测试包。");
            }
            string cookedShadersRpf = Path.Combine(_assetsDir, "shaders.rpf");
            if (!HasG6prFooter(cookedShadersRpf)) {
                throw new InvalidOperationException("缺少已烘焙的 G6PR assets\\shaders.rpf，请先完成第 6 步。");
            }
            if (!File.Exists(origShadersRpf) || !File.Exists(exePath)) {
                throw new InvalidOperationException("更新 PSO v6 缓存需要只读访问 1.0.2.1 原件中的 shaders.rpf 与 game_scarlett_master.exe(.bak)。");
            }

            // Clean up any leftover legacy fake-host directory from pre-migration builds.
            try {
                string legacyHost = Path.Combine(_buildDir, "pso_prewarm_host");
                if (Directory.Exists(legacyHost)) Directory.Delete(legacyHost, true);
            } catch { }

            string cachePath = Path.Combine(_buildDir, string.Format("pso_cache_w{0}_v6.bin", wave));
            string cacheBaseFile = Path.Combine(_checkpointDir, "step8_cache_base.txt");
            string psoToken = GetPsoToken();
            bool needFresh = true;
            if (File.Exists(cachePath) && File.Exists(cacheBaseFile)) {
                string prevBase = File.ReadAllText(cacheBaseFile, Encoding.UTF8).Trim();
                if (string.Equals(prevBase, psoToken, StringComparison.Ordinal)) {
                    needFresh = false;
                    AppendLog("检测到同显卡/同驱动中断的 PSO v6 缓存，将从断点增量续编（不重编已缓存项）");
                }
            }
            File.WriteAllText(cacheBaseFile, psoToken, new UTF8Encoding(false));

            string psoLog = Path.Combine(_buildDir, "pso_prewarm.log");
            string args = BuildStep8PsoArgs(
                _assetsDir, cookedShadersRpf, origShadersRpf, exePath, _embShDir,
                wave, manGz, cachePath, psoLog, threads, needFresh);

            long lastTotal = 106564;
            SetProgress(8, "PSO v6 预编译（真 exe）", 0, lastTotal, 0.0);
            RunInGamePrewarm(gameExe, args, delegate(string step, long d, long t) {
                if (step == "pso" && t > 0) {
                    lastTotal = t;
                    SetProgress(8, "PSO v6 预编译（真 exe）", d, t, (double)d / t * 0.96);
                }
            });
            // P0-1: Launch a true independent child process (`--prewarm-selfcheck`, minimal device)
            // sampling 20 early + 20 late CS/Mesh/Gfx PSOs to verify cross-process driver cache reuse.
            string selfcheckLog = Path.Combine(_buildDir, "pso_selfcheck_standalone.log");
            string selfcheckArgs = BuildStep8SelfcheckArgs(
                _assetsDir, cookedShadersRpf, origShadersRpf, exePath, _embShDir,
                wave, manGz, cachePath, selfcheckLog, 40);
            SetProgress(8, "校验 PSO 跨进程缓存（独立进程）", lastTotal, lastTotal, 0.98);
            RunInGamePrewarmSelfcheck(gameExe, selfcheckArgs, psoLog, selfcheckLog);
            SetProgress(8, "PSO v6 预编译（真 exe）", lastTotal, lastTotal, 1.0);
        }

        private void LaunchGameAndWait() {
            SyncRuntimeDllsToOutputAssets();
            string gameExe = Path.Combine(_assetsDir, "doomsday.exe");
            if (!File.Exists(gameExe)) {
                throw new InvalidOperationException("未找到 assets\\doomsday.exe，请先完成转译。");
            }
            Directory.CreateDirectory(Path.Combine(_buildDir, "temp"));
            Directory.CreateDirectory(Path.Combine(_buildDir, "saves", "xgamesave"));
            Directory.CreateDirectory(Path.Combine(_buildDir, "captures"));
            string playtestsDir = Path.Combine(_buildDir, "playtests");
            Directory.CreateDirectory(playtestsDir);

            string ts = DateTime.Now.ToString("yyyyMMdd_HHmmss");
            string sessionDir = Path.Combine(playtestsDir, "session_" + ts);
            int sfx = 1;
            while (Directory.Exists(sessionDir)) {
                sessionDir = Path.Combine(playtestsDir, "session_" + ts + "_" + (sfx++));
            }
            Directory.CreateDirectory(sessionDir);

            string deskMode = DetectDesktopMode();
            string launchDisplayMode = NormalizeDisplayModeOrFallbackStatic(_displayMode, DefaultDisplayMode);
            SaveLauncherPrefs();
            AppendLog(string.Format(CultureInfo.InvariantCulture,
                "=== 启动游戏: {0} | 分辨率={1} (桌面={2}) | 鼠标灵敏度={3:F2}°/格 | 反转Y={4} | 会话目录={5} ===",
                gameExe, launchDisplayMode, deskMode, _mouseSensDegPerCount, _mouseInvertY ? 1 : 0, sessionDir));

            RunOnUi(delegate {
                if (_isClosingOrClosed) return;
                _currentProgressPermille = 1000;
                SetConvertingVisualMode(false);
                if (_lblHomeEyebrow != null) _lblHomeEyebrow.Text = "GAME SESSION ACTIVE · AMBIENT FX PAUSED";
                if (_lblHomeSubtitle != null) _lblHomeSubtitle.Text = "游戏运行中…（原生键鼠 / 手柄均可用；按 F9 标记异常、Alt+Enter 切窗；退出后恢复）";
                if (_lblStepStatus != null) _lblStepStatus.Text = "游戏运行中…（原生键鼠 / 手柄均可用；按 F9 标记异常、Alt+Enter 切窗；退出后恢复）";
                UpdateEclipseProgressArc(1000, true);
            });

            var psi = new ProcessStartInfo();
            psi.FileName = gameExe;
            psi.WorkingDirectory = _assetsDir;
            psi.UseShellExecute = false;

            // Heavy GPU-hang diagnostic flags default OFF per AGENTS.md §2 (zero steady-state overhead);
            // shared helper keeps D3D12/diagnostic env identical to Step 8 `assets\doomsday.exe --prewarm-pso`.
            ApplyGameDiagEnvStatic(
                delegate(string k, string v) { psi.EnvironmentVariables[k] = v; },
                _assetsDir,
                _buildDir,
                false,
                launchDisplayMode,
                _mouseSensDegPerCount,
                _mouseInvertY,
                sessionDir);

            DateTime launchUtc = DateTime.UtcNow.AddSeconds(-2);
            int exitCode = 0;
            SetGameRunningState(true);
            try {
                using (var proc = Process.Start(psi)) {
                    proc.WaitForExit();
                    exitCode = proc.ExitCode;
                }
            } finally {
                SetGameRunningState(false);
            }

            // Archive session logs, WER LiveKernelEvent report, & any newly created crash minidumps
            string werPath = Path.Combine(_buildDir, "wer_events.txt");
            if (exitCode != 0) {
                CollectWerEvents(launchUtc, werPath);
            }
            int newDumps = 0;
            try {
                string logOut = Path.Combine(sessionDir, "logs");
                Directory.CreateDirectory(logOut);
                foreach (string fn in new[] { "doomsday_native.log", "doomsday_native_prewarm.log", "doomsday_native_selfcheck.log", "doomsday.log", "pso_prewarm.log", "pso_selfcheck_standalone.log", "stutter_frame_times.tsv", "frame_times_3d.tsv", "gfx_pso_manifest.tsv", "wer_events.txt" }) {
                    string s = Path.Combine(_buildDir, fn);
                    if (File.Exists(s)) File.Copy(s, Path.Combine(logOut, fn), true);
                }
                foreach (string pat in new[] { "crash-*.dmp", "blackbox_*.txt", "env_snapshot*.txt", "auto_lowfps_*.txt" }) {
                    foreach (string f in Directory.GetFiles(_buildDir, pat, SearchOption.TopDirectoryOnly)) {
                        var fi = new FileInfo(f);
                        if (fi.LastWriteTimeUtc >= launchUtc) {
                            File.Copy(f, Path.Combine(logOut, fi.Name), true);
                            if (pat == "crash-*.dmp") newDumps++;
                        }
                    }
                }
                string tempDir = Path.Combine(_buildDir, "temp");
                if (Directory.Exists(tempDir)) {
                    foreach (string cl in Directory.GetFiles(tempDir, "*.crash.log", SearchOption.TopDirectoryOnly)) {
                        var fi = new FileInfo(cl);
                        if (fi.LastWriteTimeUtc >= launchUtc) {
                            File.Copy(cl, Path.Combine(logOut, fi.Name), true);
                        }
                    }
                }
            } catch { }

            string hexCode = string.Format("0x{0:X8}", unchecked((uint)exitCode));
            AppendLog(string.Format("=== 游戏已退出，退出码={0} ({1}) | CPU版本={2} | 本次崩溃转储={3} ===",
                hexCode, exitCode, GetCpuProfile(), newDumps));
            if (exitCode != 0) {
                ShowError(string.Format("游戏异常退出（退出码 {0}）。请先不要重启，直接点击“导出日志”并将生成的压缩包发回排查。", hexCode));
            }
        }

        private static void DetectDesktopSize(out int width, out int height) {
            width = 1920;
            height = 1080;
            try {
                byte[] dm = new byte[220];
                BitConverter.GetBytes((ushort)220).CopyTo(dm, 68);
                if (NativeWin32.EnumDisplaySettingsW(IntPtr.Zero, -1, dm)) {
                    uint w = BitConverter.ToUInt32(dm, 172) & 0xFFFFFFFEu;
                    uint h = BitConverter.ToUInt32(dm, 176) & 0xFFFFFFFEu;
                    if (w >= 640 && h >= 360) {
                        width = (int)w;
                        height = (int)h;
                    }
                }
            } catch { }
        }

        private static string DetectDesktopMode() {
            int w, h;
            DetectDesktopSize(out w, out h);
            return w + "x" + h;
        }

        internal static int ExportFeedbackZipFiles(
            string buildDir,
            string zipPath,
            bool collectWer,
            Action<string> logFn,
            string fallbackLauncherLogText)
        {
            if (collectWer && !string.IsNullOrEmpty(buildDir) && Directory.Exists(buildDir)) {
                CollectWerEventsStatic(DateTime.UtcNow.AddHours(-2), Path.Combine(buildDir, "wer_events.txt"), logFn);
            }
            string[] allowedExact = new string[] {
                "launcher.log", "doomsday_native.log", "doomsday_native_prewarm.log", "doomsday_native_selfcheck.log", "doomsday.log", "pso_prewarm.log", "pso_selfcheck_standalone.log",
                "stutter_frame_times.tsv", "frame_times_3d.tsv", "gfx_pso_manifest.tsv",
                "wer_events.txt", "version.txt"
            };
            var filesToPack = new List<KeyValuePair<string, string>>();
            var packedNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            bool hasLauncherLog = false;
            if (!string.IsNullOrEmpty(buildDir) && Directory.Exists(buildDir)) {
                foreach (string fn in allowedExact) {
                    string p = Path.Combine(buildDir, fn);
                    if (File.Exists(p) && packedNames.Add(fn)) {
                        filesToPack.Add(new KeyValuePair<string, string>(fn, p));
                        if (string.Equals(fn, "launcher.log", StringComparison.OrdinalIgnoreCase)) hasLauncherLog = true;
                    }
                }
                foreach (string pat in new[] { "crash-*.dmp", "blackbox_*.txt", "env_snapshot*.txt", "auto_lowfps_*.txt" }) {
                    foreach (string f in Directory.GetFiles(buildDir, pat, SearchOption.TopDirectoryOnly)) {
                        string bn = Path.GetFileName(f);
                        if (packedNames.Add(bn)) {
                            filesToPack.Add(new KeyValuePair<string, string>(bn, f));
                        }
                    }
                }
                string tempDir = Path.Combine(buildDir, "temp");
                if (Directory.Exists(tempDir)) {
                    foreach (string cl in Directory.GetFiles(tempDir, "*.crash.log", SearchOption.TopDirectoryOnly)) {
                        string bn = Path.GetFileName(cl);
                        if (packedNames.Add(bn)) {
                            filesToPack.Add(new KeyValuePair<string, string>(bn, cl));
                        }
                    }
                }
                string playtestsDir = Path.Combine(buildDir, "playtests");
                if (Directory.Exists(playtestsDir)) {
                    string[] markTextFiles = new string[] {
                        "mark.json", "teleport.txt", "telemetry_30s.tsv", "frames_pts.tsv", "gpu_pass_top.txt", "mem_ledger.txt"
                    };
                    var allMarkDirs = new List<KeyValuePair<string, string>>();
                    foreach (string sessDir in Directory.GetDirectories(playtestsDir, "session_*", SearchOption.TopDirectoryOnly)) {
                        string sessName = Path.GetFileName(sessDir);
                        string sessLogsDir = Path.Combine(sessDir, "logs");
                        if (Directory.Exists(sessLogsDir)) {
                            foreach (string pat in new[] { "crash-*.dmp", "blackbox_*.txt", "env_snapshot*.txt", "*.crash.log" }) {
                                foreach (string f in Directory.GetFiles(sessLogsDir, pat, SearchOption.TopDirectoryOnly)) {
                                    string bn = Path.GetFileName(f);
                                    if (packedNames.Add(bn)) {
                                        filesToPack.Add(new KeyValuePair<string, string>(bn, f));
                                    }
                                }
                            }
                        }
                        foreach (string lf in Directory.GetFiles(sessDir, "auto_lowfps_*.txt", SearchOption.TopDirectoryOnly)) {
                            string lbn = Path.GetFileName(lf);
                            string entryKey = "marks/" + sessName + "/" + lbn;
                            if (packedNames.Add(entryKey)) {
                                filesToPack.Add(new KeyValuePair<string, string>(entryKey, lf));
                            }
                        }
                        foreach (string mDir in Directory.GetDirectories(sessDir, "mark_*", SearchOption.TopDirectoryOnly)) {
                            string mName = Path.GetFileName(mDir);
                            allMarkDirs.Add(new KeyValuePair<string, string>(sessName + "/" + mName, mDir));
                            foreach (string mf in markTextFiles) {
                                string mp = Path.Combine(mDir, mf);
                                if (File.Exists(mp)) {
                                    string entryKey = "marks/" + sessName + "/" + mName + "/" + mf;
                                    if (packedNames.Add(entryKey)) {
                                        filesToPack.Add(new KeyValuePair<string, string>(entryKey, mp));
                                    }
                                }
                            }
                        }
                    }
                    // Sort marks newest-first and pack F9 screenshots (frame.png, latest 6) and
                    // replay clips (clip.mp4, latest 3) automatically within an 80 MiB media budget
                    // so visual bug reports always include raw screenshots & clips without player action.
                    allMarkDirs.Sort(delegate(KeyValuePair<string, string> a, KeyValuePair<string, string> b) {
                        DateTime ta = Directory.GetLastWriteTimeUtc(a.Value);
                        DateTime tb = Directory.GetLastWriteTimeUtc(b.Value);
                        int cmp = tb.CompareTo(ta);
                        return cmp != 0 ? cmp : string.Compare(b.Key, a.Key, StringComparison.OrdinalIgnoreCase);
                    });
                    const long MaxMarkMediaBytes = 80L * 1024L * 1024L;
                    long packedMediaBytes = 0;
                    int pngPacked = 0;
                    int mp4Packed = 0;
                    foreach (var mk in allMarkDirs) {
                        if (pngPacked < 6) {
                            string pngPath = Path.Combine(mk.Value, "frame.png");
                            if (File.Exists(pngPath)) {
                                long sz = new FileInfo(pngPath).Length;
                                if (pngPacked == 0 || packedMediaBytes + sz <= MaxMarkMediaBytes) {
                                    string entryKey = "marks/" + mk.Key + "/frame.png";
                                    if (packedNames.Add(entryKey)) {
                                        filesToPack.Add(new KeyValuePair<string, string>(entryKey, pngPath));
                                        packedMediaBytes += sz;
                                        pngPacked++;
                                    }
                                }
                            }
                        }
                    }
                    foreach (var mk in allMarkDirs) {
                        if (mp4Packed < 3) {
                            string mp4Path = Path.Combine(mk.Value, "clip.mp4");
                            if (File.Exists(mp4Path)) {
                                long sz = new FileInfo(mp4Path).Length;
                                if (packedMediaBytes + sz <= MaxMarkMediaBytes) {
                                    string entryKey = "marks/" + mk.Key + "/clip.mp4";
                                    if (packedNames.Add(entryKey)) {
                                        filesToPack.Add(new KeyValuePair<string, string>(entryKey, mp4Path));
                                        packedMediaBytes += sz;
                                        mp4Packed++;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            bool addFallbackLog = !hasLauncherLog && !string.IsNullOrEmpty(fallbackLauncherLogText);
            if (filesToPack.Count == 0 && !addFallbackLog) {
                return 0;
            }
            string zipDir = Path.GetDirectoryName(zipPath);
            if (!string.IsNullOrEmpty(zipDir)) Directory.CreateDirectory(zipDir);
            if (File.Exists(zipPath)) File.Delete(zipPath);

            using (var archive = ZipFile.Open(zipPath, ZipArchiveMode.Create)) {
                foreach (var kv in filesToPack) {
                    // Copy via FileShare.ReadWrite so active launcher.log can always be zipped cleanly.
                    // Store already-compressed .png/.mp4 without re-deflating for fast feedback export.
                    bool preCompressed = kv.Key.EndsWith(".png", StringComparison.OrdinalIgnoreCase)
                        || kv.Key.EndsWith(".mp4", StringComparison.OrdinalIgnoreCase);
                    var entry = archive.CreateEntry(
                        kv.Key,
                        preCompressed ? CompressionLevel.NoCompression : CompressionLevel.Optimal);
                    using (var src = new FileStream(kv.Value, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
                    using (var dst = entry.Open()) {
                        src.CopyTo(dst);
                    }
                }
                if (addFallbackLog) {
                    var entry = archive.CreateEntry("launcher.log", CompressionLevel.Optimal);
                    byte[] bytes = new UTF8Encoding(false).GetBytes(fallbackLauncherLogText);
                    using (var dst = entry.Open()) {
                        dst.Write(bytes, 0, bytes.Length);
                    }
                }
            }
            return filesToPack.Count + (addFallbackLog ? 1 : 0);
        }

        private void CollectWerEvents(DateTime sinceUtc, string outPath) {
            CollectWerEventsStatic(sinceUtc, outPath, AppendLog);
        }

        private static void CollectWerEventsStatic(DateTime sinceUtc, string outPath, Action<string> logFn) {
            var sb = new StringBuilder();
            sb.AppendLine("=== Windows TDR Registry & WER LiveKernelEvent Report ===");
            sb.AppendLine("CollectedUtc: " + DateTime.UtcNow.ToString("o", CultureInfo.InvariantCulture));
            sb.AppendLine("SinceUtc    : " + sinceUtc.ToString("o", CultureInfo.InvariantCulture));
            sb.AppendLine();

            // 1. Read-only GraphicsDrivers TDR settings (no admin required)
            sb.AppendLine("[1] HKLM\\SYSTEM\\CurrentControlSet\\Control\\GraphicsDrivers");
            try {
                using (var key = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\GraphicsDrivers", false)) {
                    if (key != null) {
                        foreach (string vname in new[] { "TdrLevel", "TdrDelay", "TdrDdiDelay", "TdrLimitCount", "TdrLimitTime" }) {
                            object v = key.GetValue(vname);
                            sb.AppendLine("  " + vname + " = " + (v != null ? v.ToString() : "<default/unset>"));
                        }
                    } else {
                        sb.AppendLine("  <key not found>");
                    }
                }
            } catch (Exception ex) {
                sb.AppendLine("  <registry read error: " + ex.Message + ">");
            }
            sb.AppendLine();

            // 2. Non-admin wevtutil query of Application log for Windows Error Reporting (LiveKernelEvent 141/117, APPCRASH)
            sb.AppendLine("[2] wevtutil Application / Windows Error Reporting (last 2 hours, max 25 events)");
            try {
                var psi = new ProcessStartInfo();
                psi.FileName = Path.Combine(Environment.SystemDirectory, "wevtutil.exe");
                psi.Arguments = "qe Application \"/q:*[System[Provider[@Name='Windows Error Reporting'] and TimeCreated[timediff(@SystemTime) <= 7200000]]]\" /f:text /c:25 /rd:true";
                psi.UseShellExecute = false;
                psi.CreateNoWindow = true;
                psi.RedirectStandardOutput = true;
                psi.RedirectStandardError = true;
                psi.StandardOutputEncoding = Encoding.Default;
                psi.StandardErrorEncoding = Encoding.Default;
                using (var p = Process.Start(psi)) {
                    string stdout = p.StandardOutput.ReadToEnd();
                    string stderr = p.StandardError.ReadToEnd();
                    p.WaitForExit(5000);
                    if (!string.IsNullOrWhiteSpace(stdout)) {
                        sb.AppendLine(stdout.TrimEnd());
                    } else {
                        sb.AppendLine("  <no WER events in Application log within last 2 hours>");
                    }
                    if (!string.IsNullOrWhiteSpace(stderr)) {
                        sb.AppendLine("  [wevtutil stderr] " + stderr.Trim());
                    }
                }
            } catch (Exception ex) {
                sb.AppendLine("  <wevtutil failed: " + ex.Message + ">");
            }
            sb.AppendLine();

            // 3. Summary lines from recent Report.wer files (LiveKernelEvent / doomsday) in ProgramData\Microsoft\Windows\WER
            sb.AppendLine("[3] Recent WER ReportArchive / ReportQueue summaries (LiveKernelEvent / doomsday)");
            try {
                string werRoot = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData), "Microsoft", "Windows", "WER");
                DateTime cutoff = sinceUtc < DateTime.UtcNow.AddHours(-2) ? DateTime.UtcNow.AddHours(-2) : sinceUtc.AddMinutes(-5);
                int found = 0;
                foreach (string sub in new[] { "ReportArchive", "ReportQueue" }) {
                    string dir = Path.Combine(werRoot, sub);
                    if (!Directory.Exists(dir)) continue;
                    string[] subdirs;
                    try { subdirs = Directory.GetDirectories(dir); } catch { continue; }
                    Array.Sort(subdirs, delegate(string a, string b) {
                        try { return Directory.GetLastWriteTimeUtc(b).CompareTo(Directory.GetLastWriteTimeUtc(a)); } catch { return 0; }
                    });
                    foreach (string sd in subdirs) {
                        if (found >= 10) break;
                        string name = Path.GetFileName(sd);
                        if (name.IndexOf("LiveKernelEvent", StringComparison.OrdinalIgnoreCase) < 0 &&
                            name.IndexOf("doomsday", StringComparison.OrdinalIgnoreCase) < 0 &&
                            name.IndexOf("Kernel", StringComparison.OrdinalIgnoreCase) < 0) {
                            continue;
                        }
                        DateTime mtime;
                        try { mtime = Directory.GetLastWriteTimeUtc(sd); } catch { continue; }
                        if (mtime < cutoff) continue;
                        string rpt = Path.Combine(sd, "Report.wer");
                        if (!File.Exists(rpt)) continue;
                        found++;
                        sb.AppendLine(string.Format("--- {0}/{1} (mtimeUtc={2:o}) ---", sub, name, mtime));
                        try {
                            foreach (string ln in File.ReadAllLines(rpt, Encoding.Unicode)) {
                                if (ln.StartsWith("EventType=", StringComparison.OrdinalIgnoreCase) ||
                                    ln.StartsWith("FriendlyEventName=", StringComparison.OrdinalIgnoreCase) ||
                                    ln.StartsWith("EventTime=", StringComparison.OrdinalIgnoreCase) ||
                                    ln.StartsWith("AppName=", StringComparison.OrdinalIgnoreCase) ||
                                    ln.StartsWith("Sig[", StringComparison.OrdinalIgnoreCase) ||
                                    ln.StartsWith("DynamicSig[", StringComparison.OrdinalIgnoreCase) ||
                                    ln.StartsWith("ReportIdentifier=", StringComparison.OrdinalIgnoreCase) ||
                                    ln.StartsWith("NsAppName=", StringComparison.OrdinalIgnoreCase) ||
                                    ln.StartsWith("UploadTime=", StringComparison.OrdinalIgnoreCase) ||
                                    ln.StartsWith("Response.Bucket", StringComparison.OrdinalIgnoreCase)) {
                                    sb.AppendLine("  " + ln);
                                }
                            }
                        } catch (Exception rex) {
                            sb.AppendLine("  <read error: " + rex.Message + ">");
                        }
                    }
                }
                if (found == 0) sb.AppendLine("  <no matching Report.wer found within window>");
            } catch (Exception ex) {
                sb.AppendLine("  <WER directory scan error: " + ex.Message + ">");
            }

            try {
                File.WriteAllText(outPath, sb.ToString(), new UTF8Encoding(false));
                if (logFn != null) logFn("已收集 Windows TDR / WER LiveKernelEvent 记录: " + outPath);
            } catch (Exception ex) {
                if (logFn != null) logFn("WARN: 写入 wer_events.txt 失败: " + ex.Message);
            }
        }

        private void OnExportLogsClicked(object sender, EventArgs e) {
            try {
                string fallbackLogText = null;
                lock (_logFileLock) {
                    if (_startupLogBuffer.Count > 0) {
                        fallbackLogText = string.Join(Environment.NewLine, _startupLogBuffer.ToArray()) + Environment.NewLine;
                    }
                }
                string zipName = "Feedback-" + DateTime.Now.ToString("yyyyMMdd-HHmmss") + ".zip";
                string zipPath = Path.Combine(_rootDir, zipName);
                int packed = ExportFeedbackZipFiles(_buildDir, zipPath, true, AppendLog, fallbackLogText);
                if (packed == 0) {
                    MessageBox.Show(this, "当前还没有可导出的运行日志。", "导出日志", MessageBoxButton.OK, MessageBoxImage.Information);
                    return;
                }
                AppendLog("已导出反馈日志压缩包: " + zipPath);
                try {
                    Process.Start("explorer.exe", "/select," + Quote(zipPath));
                } catch { }
                MessageBox.Show(this,
                    "反馈日志已导出到：\n" + zipPath + "\n\n请私下发送此压缩包，并附显卡型号、驱动版本和复现步骤。\n（日志可能含本机路径，请勿公开发布；切勿发送游戏文件或存档。）",
                    "导出日志成功", MessageBoxButton.OK, MessageBoxImage.Information);
            } catch (Exception ex) {
                AppendLog("ERROR ExportLogs: " + ex);
                ShowError("导出日志失败：" + ex.Message);
            }
        }

        private void RunTool(int stepIndex, string label, string exeName, string arguments, Action<string, long, long> onProgress) {
            RunToolEx(stepIndex, label, exeName, arguments, onProgress, null, null);
        }

        private void RunToolEx(int stepIndex, string label, string exeName, string arguments, Action<string, long, long> onProgress, Action<string> onStdoutLine) {
            RunToolEx(stepIndex, label, exeName, arguments, onProgress, onStdoutLine, null);
        }

        internal static ProcessStartInfo CreateToolStartInfoStatic(
            string exePath,
            string arguments,
            string workingDir,
            string assetsDir,
            string buildDir,
            Dictionary<string, string> extraEnv)
        {
            var psi = new ProcessStartInfo();
            psi.FileName = exePath;
            psi.Arguments = arguments;
            if (!string.IsNullOrEmpty(workingDir)) psi.WorkingDirectory = workingDir;
            psi.UseShellExecute = false;
            psi.CreateNoWindow = true;
            psi.RedirectStandardOutput = true;
            psi.RedirectStandardError = true;
            psi.StandardOutputEncoding = Encoding.UTF8;
            psi.StandardErrorEncoding = Encoding.UTF8;
            if (!string.IsNullOrEmpty(assetsDir)) psi.EnvironmentVariables["GTA6_ASSETS_DIR"] = assetsDir;
            if (!string.IsNullOrEmpty(buildDir)) psi.EnvironmentVariables["GTA6_BUILD_DIR"] = buildDir;
            if (extraEnv != null) {
                foreach (var kv in extraEnv) {
                    psi.EnvironmentVariables[kv.Key] = kv.Value;
                }
            }
            return psi;
        }

        internal sealed class TrackedProcessRunResult {
            public int Pid;
            public int ExitCode;
            public double WallSec;
            public double CpuUserSec;
            public double CpuKernelSec;
            public ulong ReadBytes;
            public ulong WriteBytes;
            public ulong ReadOps;
            public ulong WriteOps;
        }

        // Single production process execution path shared by RunToolEx and regression tests:
        // Attaches the live Process to lifecycleState right after proc.Start() and detaches+captures its real
        // OS ExitCode in finally BEFORE proc.Dispose(), ensuring wake decisions always see true OS exit status.
        internal static TrackedProcessRunResult RunTrackedProcessWithLifecycleStatic(
            ProcessStartInfo psi,
            object procLock,
            List<IntPtr> activeJobs,
            List<Process> activeChildren,
            Func<bool> isCanceled,
            Action killAll,
            ProcessPriorityClass? priority,
            Action<string> onStdoutLine,
            Action<string> onStderrLine,
            Step5SignalState lifecycleState,
            Action onAfterWaitBeforeDetach = null)
        {
            if (isCanceled != null && isCanceled()) throw new OperationCanceledException();
            var res = new TrackedProcessRunResult();
            var sw = Stopwatch.StartNew();
            IntPtr hJob = IntPtr.Zero;
            bool inJob = false;
            using (var proc = new Process()) {
                try {
                    proc.StartInfo = psi;
                    proc.OutputDataReceived += delegate(object s, DataReceivedEventArgs ev) {
                        if (ev.Data != null && onStdoutLine != null) onStdoutLine(ev.Data);
                    };
                    proc.ErrorDataReceived += delegate(object s, DataReceivedEventArgs ev) {
                        if (ev.Data != null && onStderrLine != null) onStderrLine(ev.Data);
                    };

                    try {
                        hJob = NativeWin32.CreateJobObjectW(IntPtr.Zero, null);
                    } catch { hJob = IntPtr.Zero; }

                    proc.Start();
                    res.Pid = proc.Id;
                    if (lifecycleState != null) {
                        lifecycleState.AttachLiveProcess(proc);
                    }
                    if (hJob != IntPtr.Zero) {
                        try { inJob = NativeWin32.AssignProcessToJobObject(hJob, proc.Handle); } catch { inJob = false; }
                    }
                    if (priority.HasValue) {
                        try { proc.PriorityClass = priority.Value; } catch { }
                    }
                    bool canceledAtStart = false;
                    lock (procLock) {
                        activeChildren.Add(proc);
                        if (inJob && hJob != IntPtr.Zero) activeJobs.Add(hJob);
                        canceledAtStart = (isCanceled != null && isCanceled());
                    }
                    if (canceledAtStart && killAll != null) {
                        killAll();
                    }
                    try {
                        proc.BeginOutputReadLine();
                        proc.BeginErrorReadLine();
                        proc.WaitForExit();
                    } finally {
                        lock (procLock) {
                            activeChildren.Remove(proc);
                            if (inJob && hJob != IntPtr.Zero) activeJobs.Remove(hJob);
                        }
                    }
                    sw.Stop();
                    res.WallSec = sw.Elapsed.TotalSeconds;

                    bool gotStats = false;
                    if (inJob && hJob != IntPtr.Zero) {
                        NativeWin32.JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION jinfo;
                        uint retLen = 0;
                        if (NativeWin32.QueryInformationJobObject(
                            hJob,
                            NativeWin32.JobObjectBasicAndIoAccountingInformation,
                            out jinfo,
                            (uint)Marshal.SizeOf(typeof(NativeWin32.JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION)),
                            out retLen)) {
                            res.CpuUserSec = jinfo.BasicInfo.TotalUserTime / 1e7;
                            res.CpuKernelSec = jinfo.BasicInfo.TotalKernelTime / 1e7;
                            res.ReadBytes = jinfo.IoInfo.ReadTransferCount;
                            res.WriteBytes = jinfo.IoInfo.WriteTransferCount;
                            res.ReadOps = jinfo.IoInfo.ReadOperationCount;
                            res.WriteOps = jinfo.IoInfo.WriteOperationCount;
                            gotStats = true;
                        }
                    }
                    if (!gotStats) {
                        long cT, eT, kT, uT;
                        if (NativeWin32.GetProcessTimes(proc.Handle, out cT, out eT, out kT, out uT)) {
                            res.CpuUserSec = uT / 1e7;
                            res.CpuKernelSec = kT / 1e7;
                        }
                        NativeWin32.IO_COUNTERS io;
                        if (NativeWin32.GetProcessIoCounters(proc.Handle, out io)) {
                            res.ReadBytes = io.ReadTransferCount;
                            res.WriteBytes = io.WriteTransferCount;
                            res.ReadOps = io.ReadOperationCount;
                            res.WriteOps = io.WriteOperationCount;
                        }
                    }
                    if (onAfterWaitBeforeDetach != null) {
                        onAfterWaitBeforeDetach();
                    }
                    res.ExitCode = proc.ExitCode;
                } finally {
                    if (lifecycleState != null) {
                        lifecycleState.DetachAndCaptureProcessExit(proc);
                    }
                    if (hJob != IntPtr.Zero) {
                        NativeWin32.CloseHandle(hJob);
                        hJob = IntPtr.Zero;
                    }
                }
            }
            return res;
        }

        private void RunToolEx(int stepIndex, string label, string exeName, string arguments, Action<string, long, long> onProgress, Action<string> onStdoutLine, Dictionary<string, string> extraEnv, Step5SignalState lifecycleState = null, Action<string, long, long, long, long> onWeightedProgress = null) {
            CheckCanceled();
            string exePath = Path.Combine(_toolsDir, exeName);
            if (!File.Exists(exePath)) {
                throw new InvalidOperationException("缺少工具文件：tools\\" + exeName + "，请重新解压测试包。");
            }
            AppendLog(">> " + exeName + " " + arguments);

            var psi = CreateToolStartInfoStatic(exePath, arguments, _rootDir, _assetsDir, _buildDir, extraEnv);

            string firstErrorLine = null;
            string lastErrorLine = null;
            TrackedProcessRunResult runRes = RunTrackedProcessWithLifecycleStatic(
                psi,
                _procLock,
                _activeJobs,
                _activeChildren,
                delegate { return _cancelRequested; },
                KillActiveChild,
                _toolPriority,
                delegate(string line) {
                    if (line.StartsWith("@@PROGRESS ", StringComparison.Ordinal)) {
                        if (onWeightedProgress != null) {
                            string pStep; long pDone, pTotal, pWorkDone, pWorkTotal;
                            if (TryParseProgressLineStatic(line, out pStep, out pDone, out pTotal, out pWorkDone, out pWorkTotal)) {
                                onWeightedProgress(pStep, pDone, pTotal, pWorkDone, pWorkTotal);
                            }
                        } else if (onProgress != null) {
                            ParseProgressLine(line, onProgress);
                        }
                    } else if (line.StartsWith("@@", StringComparison.Ordinal)) {
                        if (onStdoutLine != null) onStdoutLine(line);
                    } else {
                        AppendLog(line);
                        if (onStdoutLine != null) onStdoutLine(line);
                        if (line.IndexOf("ERROR", StringComparison.OrdinalIgnoreCase) >= 0) {
                            if (firstErrorLine == null) firstErrorLine = line.Trim();
                            lastErrorLine = line.Trim();
                        }
                    }
                },
                delegate(string line) {
                    AppendLog("[ERR] " + line);
                    string trimmed = line.Trim();
                    if (trimmed.Length > 0 &&
                        !trimmed.StartsWith("For more information", StringComparison.OrdinalIgnoreCase) &&
                        !trimmed.StartsWith("Usage:", StringComparison.OrdinalIgnoreCase)) {
                        if (firstErrorLine == null) firstErrorLine = trimmed;
                        lastErrorLine = trimmed;
                    }
                },
                lifecycleState,
                null);

            RecordProfileMetric(new ProfileMetric {
                Step = stepIndex,
                Kind = "tool",
                Name = label,
                WallSec = runRes.WallSec,
                CpuUserSec = runRes.CpuUserSec,
                CpuKernelSec = runRes.CpuKernelSec,
                ReadBytes = runRes.ReadBytes,
                WriteBytes = runRes.WriteBytes,
                ReadOps = runRes.ReadOps,
                WriteOps = runRes.WriteOps,
                Priority = _toolPriority.ToString()
            });

            CheckCanceled();
            if (runRes.ExitCode != 0) {
                string reason = !string.IsNullOrEmpty(firstErrorLine) ? firstErrorLine : lastErrorLine;
                string extra = string.IsNullOrEmpty(reason) ? "" : ("\n原因：" + reason);
                throw new InvalidOperationException(string.Format(
                    "工具 {0} 执行失败（退出码 {1}）。{2}", exeName, runRes.ExitCode, extra));
            }
        }

        internal static bool TryParseProgressLineStatic(
            string line,
            out string step,
            out long done,
            out long total,
            out long workDone,
            out long workTotal)
        {
            step = "";
            done = 0;
            total = 0;
            workDone = 0;
            workTotal = 0;
            if (string.IsNullOrEmpty(line) || !line.StartsWith("@@PROGRESS ", StringComparison.Ordinal)) {
                return false;
            }
            string[] tokens = line.Substring("@@PROGRESS ".Length).Split(' ');
            foreach (string tok in tokens) {
                int eq = tok.IndexOf('=');
                if (eq <= 0) continue;
                string k = tok.Substring(0, eq);
                string v = tok.Substring(eq + 1);
                if (k == "step") step = v;
                else if (k == "done") long.TryParse(v, NumberStyles.Integer, CultureInfo.InvariantCulture, out done);
                else if (k == "total") long.TryParse(v, NumberStyles.Integer, CultureInfo.InvariantCulture, out total);
                else if (k == "work_done") long.TryParse(v, NumberStyles.Integer, CultureInfo.InvariantCulture, out workDone);
                else if (k == "work_total") long.TryParse(v, NumberStyles.Integer, CultureInfo.InvariantCulture, out workTotal);
            }
            return total > 0;
        }

        private static void ParseProgressLine(string line, Action<string, long, long> onProgress) {
            string step;
            long done, total, workDone, workTotal;
            if (TryParseProgressLineStatic(line, out step, out done, out total, out workDone, out workTotal)) {
                onProgress(step, done, total);
            }
        }

        internal static void TerminateTrackedChildrenStatic(object procLock, List<IntPtr> activeJobs, List<Process> activeChildren) {
            lock (procLock) {
                foreach (IntPtr hj in activeJobs) {
                    try {
                        if (hj != IntPtr.Zero) NativeWin32.TerminateJobObject(hj, 1);
                    } catch { }
                }
                foreach (Process child in activeChildren) {
                    try {
                        if (!child.HasExited) {
                            int pid = child.Id;
                            try {
                                var tk = new ProcessStartInfo("taskkill.exe", "/PID " + pid + " /T /F");
                                tk.UseShellExecute = false;
                                tk.CreateNoWindow = true;
                                using (var p = Process.Start(tk)) { p.WaitForExit(3000); }
                            } catch { }
                            try { if (!child.HasExited) child.Kill(); } catch { }
                        }
                    } catch { }
                }
            }
        }

        private void KillActiveChild() {
            VerifiedGate g = _activeGate;
            if (g != null) g.PulseCancel();
            TerminateTrackedChildrenStatic(_procLock, _activeJobs, _activeChildren);
        }

        private void CheckCanceled() {
            if (_cancelRequested) throw new OperationCanceledException();
        }

        private static string ComputeFileSha256(string path, Action<long> onBytes) {
            byte[] buf = new byte[4 * 1024 * 1024];
            long totalRead = 0;
            long lastReport = 0;
            using (var sha = SHA256.Create())
            using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read, buf.Length)) {
                int n;
                while ((n = fs.Read(buf, 0, buf.Length)) > 0) {
                    sha.TransformBlock(buf, 0, n, null, 0);
                    totalRead += n;
                    if (onBytes != null && totalRead - lastReport >= 64L * 1024L * 1024L) {
                        lastReport = totalRead;
                        onBytes(totalRead);
                    }
                }
                sha.TransformFinalBlock(buf, 0, 0);
                if (onBytes != null) onBytes(totalRead);
                return BitConverter.ToString(sha.Hash).Replace("-", "").ToUpperInvariant();
            }
        }

        private void CopyFileWithProgress(string src, string dst, Action<long> onBytes) {
            byte[] buf = new byte[8 * 1024 * 1024];
            long copied = 0;
            long lastReport = 0;
            using (var inp = new FileStream(src, FileMode.Open, FileAccess.Read, FileShare.Read, buf.Length, FileOptions.SequentialScan))
            using (var outp = new FileStream(dst, FileMode.Create, FileAccess.Write, FileShare.None, buf.Length)) {
                int n;
                while ((n = inp.Read(buf, 0, buf.Length)) > 0) {
                    CheckCanceled();
                    outp.Write(buf, 0, n);
                    copied += n;
                    if (onBytes != null && copied - lastReport >= 32L * 1024L * 1024L) {
                        lastReport = copied;
                        onBytes(copied);
                    }
                }
                if (onBytes != null) onBytes(copied);
            }
        }

        private static string Quote(string s) {
            if (s == null) return "\"\"";
            // Standard Windows CommandLineToArgvW quoting: double any trailing backslashes before closing quote.
            int trailingSlashes = 0;
            for (int i = s.Length - 1; i >= 0 && s[i] == '\\'; i--) trailingSlashes++;
            string body = s.Replace("\"", "\\\"");
            if (trailingSlashes > 0) body += new string('\\', trailingSlashes);
            return "\"" + body + "\"";
        }

        private static string SafeKey(string rel) {
            return rel.Replace('/', '_').Replace('\\', '_').Replace(':', '_');
        }
    }
}
