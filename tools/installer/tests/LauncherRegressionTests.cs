// Committed standalone regression test suite for the open-source doomsday launcher UI shell.
// Compiled directly against tools/installer/{Program.cs,LauncherDirectionH.cs,NvProfile.cs}
// with /main:GTA6Launcher.LauncherRegressionTests /define:GITHUB_RELEASE.
// Never compiled into doomsday启动器.exe.
//
// Usage:
//   LauncherRegressionTests.exe [--work-dir <isolated_dir>]
//   LauncherRegressionTests.exe --step5-worker-double --mode <hybrid-wait|pure-sw|cancel-wait> [--flag <path>] --workers <N> --out <path>

using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Threading;

namespace GTA6Launcher
{
    public static class LauncherRegressionTests
    {
        private static int _passed = 0;
        private static int _failed = 0;

        private static void Assert(bool cond, string name, string detail = null) {
            if (cond) {
                _passed++;
                Console.WriteLine("PASS " + name + (string.IsNullOrEmpty(detail) ? "" : (" :: " + detail)));
            } else {
                _failed++;
                Console.Error.WriteLine("FAIL " + name + (string.IsNullOrEmpty(detail) ? "" : (" :: " + detail)));
            }
        }

        private static string Sha256File(string path) {
            using (var sha = SHA256.Create())
            using (var fs = File.OpenRead(path)) {
                return BitConverter.ToString(sha.ComputeHash(fs)).Replace("-", "").ToUpperInvariant();
            }
        }

        // Child process mode for Issue 2 tests: real OS process with real multi-threaded workers,
        // NEVER touches GPU or hardware VCN encoding and NEVER writes large files.
        private static int RunStep5WorkerDouble(string[] args) {
            string mode = "hybrid-wait";
            string flagPath = null;
            int workers = 2;
            string outPath = null;
            for (int i = 0; i < args.Length; i++) {
                if (args[i] == "--mode" && i + 1 < args.Length) mode = args[++i];
                else if (args[i] == "--flag" && i + 1 < args.Length) flagPath = args[++i];
                else if (args[i] == "--workers" && i + 1 < args.Length) int.TryParse(args[++i], out workers);
                else if (args[i] == "--out" && i + 1 < args.Length) outPath = args[++i];
            }
            if (workers < 1) workers = 1;

            if (mode == "immediate-ok") {
                if (!string.IsNullOrEmpty(outPath)) {
                    Directory.CreateDirectory(Path.GetDirectoryName(outPath));
                    File.WriteAllText(outPath, "immediate-ok", new UTF8Encoding(false));
                }
                Console.WriteLine("@@DOUBLE_DONE mode=immediate-ok");
                return 0;
            }
            if (mode == "fail-fast") {
                Console.Error.WriteLine("simulated bink_cooker failure (exit 7)");
                return 7;
            }

            int completed = 0;
            var threads = new List<Thread>();
            if (mode == "pure-sw") {
                for (int w = 0; w < workers; w++) {
                    var th = new Thread(delegate() {
                        Thread.Sleep(60);
                        Interlocked.Increment(ref completed);
                    });
                    threads.Add(th);
                    th.Start();
                }
                foreach (var th in threads) th.Join();
                if (!string.IsNullOrEmpty(outPath)) {
                    Directory.CreateDirectory(Path.GetDirectoryName(outPath));
                    File.WriteAllText(outPath, "pure-sw-ok workers=" + completed, new UTF8Encoding(false));
                }
                Console.WriteLine("@@DOUBLE_DONE mode=pure-sw workers=" + completed);
                return 0;
            }

            // hybrid-wait or cancel-wait: SW workers poll File.Exists(flagPath) matching the video cooker SW worker contract
            int waitingReady = 0;
            for (int w = 0; w < workers; w++) {
                var th = new Thread(delegate() {
                    Interlocked.Increment(ref waitingReady);
                    while (string.IsNullOrEmpty(flagPath) || !File.Exists(flagPath)) {
                        Thread.Sleep(50);
                    }
                    Interlocked.Increment(ref completed);
                });
                threads.Add(th);
                th.Start();
            }
            while (Volatile.Read(ref waitingReady) < workers) {
                Thread.Sleep(10);
            }
            Console.WriteLine("@@DOUBLE_WAITING pid=" + Process.GetCurrentProcess().Id + " workers=" + workers);
            Console.Out.Flush();

            foreach (var th in threads) th.Join();
            if (!string.IsNullOrEmpty(outPath)) {
                Directory.CreateDirectory(Path.GetDirectoryName(outPath));
                File.WriteAllText(outPath, "woken-ok workers=" + completed, new UTF8Encoding(false));
            }
            Console.WriteLine("@@DOUBLE_DONE mode=" + mode + " workers=" + completed);
            return 0;
        }

        // =========================================================================
        // ISSUE 2 (P1): Step 5 SW wait elimination, signal failure propagation, cancel
        // =========================================================================
        private static bool IsPidAlive(int pid) {
            if (pid <= 0) return false;
            try {
                using (var p = Process.GetProcessById(pid)) {
                    return !p.HasExited;
                }
            } catch {
                return false;
            }
        }

        private static int RunTrackedChildDouble(
            string selfExe,
            string args,
            string workDir,
            object procLock,
            List<IntPtr> activeJobs,
            List<Process> activeChildren,
            Func<bool> isCanceled,
            Action killAll,
            out int childPid,
            ManualResetEventSlim onWaiting = null,
            LauncherForm.Step5SignalState lifecycleState = null,
            Action onAfterWaitBeforeDetach = null)
        {
            childPid = 0;
            if (isCanceled()) throw new OperationCanceledException();

            var psi = LauncherForm.CreateToolStartInfoStatic(selfExe, args, workDir, null, null, null);
            LauncherForm.TrackedProcessRunResult r = LauncherForm.RunTrackedProcessWithLifecycleStatic(
                psi,
                procLock,
                activeJobs,
                activeChildren,
                isCanceled,
                killAll,
                null,
                delegate(string line) {
                    if (line != null && line.StartsWith("@@DOUBLE_WAITING", StringComparison.Ordinal)) {
                        if (onWaiting != null) onWaiting.Set();
                    }
                },
                null,
                lifecycleState,
                onAfterWaitBeforeDetach);
            childPid = r.Pid;
            if (isCanceled()) throw new OperationCanceledException();
            return r.ExitCode;
        }

        private static void TestIssue2Step5Coordination(string workDir) {
            Console.WriteLine("=== [ISSUE 2] Step 5 SW wait elimination, signal publish failure & user cancel ===");
            string selfExe = typeof(LauncherRegressionTests).Assembly.Location;
            string dir = Path.Combine(workDir, "issue2_step5_dag");
            Directory.CreateDirectory(dir);

            // Verify ResolveStep5SwStartFlag contract (preserves hybrid HW+SW, eliminates pure-SW disk wait)
            string dummyFlag = Path.Combine(dir, "bink_sw_go.flag");
            Assert(LauncherForm.ResolveStep5SwStartFlag(2, dummyFlag) == dummyFlag,
                "issue2_hybrid_keeps_sw_start_flag");
            Assert(LauncherForm.ResolveStep5SwStartFlag(0, dummyFlag) == null,
                "issue2_pure_sw_eliminates_sw_start_flag");

            // Verify BuildStep5BinkArgs with ResolveStep5SwStartFlag(0, ...) has NO --sw-start-flag
            string pureSwArgs = LauncherForm.BuildStep5BinkArgs(
                @"X:\src\exe", @"X:\src", @"Y:\out\movies_pc", @"Y:\out\tmp", 4, 0,
                LauncherForm.ResolveStep5SwStartFlag(0, dummyFlag));
            Assert(pureSwArgs.Contains("--hw-encoder off") && pureSwArgs.Contains("--hw-workers 0")
                && !pureSwArgs.Contains("--sw-start-flag"),
                "issue2_pure_sw_args_omit_sw_start_flag");

            // --- Scenario 2A: Normal wake-up on signal-using path (hybrid test double, NO real HW encoder) ---
            {
                string caseDir = Path.Combine(dir, "2a_normal_wake");
                Directory.CreateDirectory(caseDir);
                string flag = Path.Combine(caseDir, "bink_sw_go.flag");
                string outMarker = Path.Combine(caseDir, "double_out.txt");
                string step5Done = Path.Combine(caseDir, "step5.done");
                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                int childPid = 0;
                int childExit = -1;
                var waitingEv = new ManualResetEventSlim(false);
                var cpuDone = new ManualResetEventSlim(false);
                Action killAll = delegate { LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren); };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                var sw = Stopwatch.StartNew();
                var thCpu = new Thread(delegate() {
                    waitingEv.Wait(5000); // wait until child SW threads are genuinely waiting on flag
                    Thread.Sleep(100);
                });
                var th5 = new Thread(delegate() {
                    try {
                        string doubleArgs = string.Format(CultureInfo.InvariantCulture,
                            "--step5-worker-double --mode hybrid-wait --flag \"{0}\" --workers 3 --out \"{1}\"", flag, outMarker);
                        childExit = RunTrackedChildDouble(selfExe, doubleArgs, caseDir, procLock, activeJobs, activeChildren,
                            delegate { return canceled; }, killAll, out childPid, waitingEv);
                        if (childExit != 0) throw new InvalidOperationException("double exit " + childExit);
                        lock (errLock) { if (firstErr != null) throw new OperationCanceledException(); }
                        if (!canceled) File.WriteAllText(step5Done, "v3:s5:ok", new UTF8Encoding(false));
                    } catch (Exception ex) {
                        recErr(ex);
                    }
                });
                thCpu.Start();
                th5.Start();
                LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, flag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    null);
                sw.Stop();
                waitingEv.Dispose();
                cpuDone.Dispose();

                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [2A NORMAL_WAKE] wall={0}ms child_pid={1} child_rc={2} alive={3} step5_done={4} err={5}",
                    sw.ElapsedMilliseconds, childPid, childExit, IsPidAlive(childPid), File.Exists(step5Done), firstErr == null ? "none" : firstErr.Message));
                Assert(firstErr == null && !canceled && childExit == 0 && !IsPidAlive(childPid)
                    && File.Exists(step5Done) && File.Exists(outMarker) && sw.ElapsedMilliseconds < 10000,
                    "issue2_2a_normal_signal_wakeup",
                    "wall=" + sw.ElapsedMilliseconds + "ms rc=" + childExit);
            }

            // --- Scenario 2B: Pure-SW multi-worker when signal path is blocked by a directory (cannot create flag!) ---
            {
                string caseDir = Path.Combine(dir, "2b_pure_sw_blocked_flag");
                Directory.CreateDirectory(caseDir);
                string blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                Directory.CreateDirectory(blockedFlag); // obstruct flag path so file creation would fail
                string outMarker = Path.Combine(caseDir, "pure_sw_out.txt");
                string step5Done = Path.Combine(caseDir, "step5.done");
                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                int childPid = 0;
                int childExit = -1;
                var cpuDone = new ManualResetEventSlim(false);
                Action killAll = delegate { LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren); };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                string effFlag = LauncherForm.ResolveStep5SwStartFlag(0, blockedFlag); // null!
                var sw = Stopwatch.StartNew();
                var thCpu = new Thread(delegate() { Thread.Sleep(120); });
                var th5 = new Thread(delegate() {
                    try {
                        while (!cpuDone.Wait(50)) {
                            if (canceled) throw new OperationCanceledException();
                        }
                        if (canceled) throw new OperationCanceledException();
                        string doubleArgs = string.Format(CultureInfo.InvariantCulture,
                            "--step5-worker-double --mode pure-sw --workers 4 --out \"{0}\"", outMarker);
                        childExit = RunTrackedChildDouble(selfExe, doubleArgs, caseDir, procLock, activeJobs, activeChildren,
                            delegate { return canceled; }, killAll, out childPid, null);
                        if (childExit != 0) throw new InvalidOperationException("double exit " + childExit);
                        if (!canceled) File.WriteAllText(step5Done, "v3:s5:pure-sw-ok", new UTF8Encoding(false));
                    } catch (Exception ex) {
                        recErr(ex);
                    }
                });
                thCpu.Start();
                th5.Start();
                LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    effFlag,
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    null);
                sw.Stop();
                cpuDone.Dispose();

                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [2B PURE_SW_NO_SIGNAL] wall={0}ms eff_flag={1} child_pid={2} child_rc={3} alive={4} step5_done={5}",
                    sw.ElapsedMilliseconds, effFlag ?? "null", childPid, childExit, IsPidAlive(childPid), File.Exists(step5Done)));
                Assert(effFlag == null && firstErr == null && !canceled && childExit == 0 && !IsPidAlive(childPid)
                    && File.Exists(step5Done) && File.Exists(outMarker) && sw.ElapsedMilliseconds < 10000,
                    "issue2_2b_pure_sw_completes_without_signal_even_when_flag_blocked",
                    "wall=" + sw.ElapsedMilliseconds + "ms rc=" + childExit);
            }

            // --- Scenario 2C: Signal-using path when signal creation fails (both missing parent dir OS error & directory collision) ---
            string[] failKinds = new string[] { "missing_parent_dir", "dir_collision" };
            foreach (string kind in failKinds) {
                string caseDir = Path.Combine(dir, "2c_signal_fail_" + kind);
                Directory.CreateDirectory(caseDir);
                string blockedFlag;
                if (kind == "missing_parent_dir") {
                    blockedFlag = Path.Combine(caseDir, "nonexistent_parent_dir", "bink_sw_go.flag");
                } else {
                    blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                    Directory.CreateDirectory(blockedFlag);
                }
                string outMarker = Path.Combine(caseDir, "never_written.txt");
                string step5Done = Path.Combine(caseDir, "step5.done");
                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                int childPid = 0;
                var waitingEv = new ManualResetEventSlim(false);
                var cpuDone = new ManualResetEventSlim(false);
                Action killAll = delegate { LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren); };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                var sw = Stopwatch.StartNew();
                var thCpu = new Thread(delegate() {
                    waitingEv.Wait(5000); // wait until child process is actively waiting on signal
                });
                var th5 = new Thread(delegate() {
                    try {
                        string doubleArgs = string.Format(CultureInfo.InvariantCulture,
                            "--step5-worker-double --mode hybrid-wait --flag \"{0}\" --workers 3 --out \"{1}\"", blockedFlag, outMarker);
                        int rc = RunTrackedChildDouble(selfExe, doubleArgs, caseDir, procLock, activeJobs, activeChildren,
                            delegate { return canceled; }, killAll, out childPid, waitingEv);
                        if (rc != 0) throw new InvalidOperationException("double exit " + rc);
                        lock (errLock) { if (firstErr != null) throw new OperationCanceledException(); }
                        if (!canceled) File.WriteAllText(step5Done, "v3:s5:must-not-write", new UTF8Encoding(false));
                    } catch (Exception ex) {
                        recErr(ex);
                    }
                });
                thCpu.Start();
                th5.Start();
                LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, blockedFlag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    null);
                sw.Stop();
                waitingEv.Dispose();
                cpuDone.Dispose();

                string errMsg = firstErr != null ? firstErr.Message : "";
                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [2C SIGNAL_FAIL:{0}] wall={1}ms child_pid={2} alive={3} th5_alive={4} step5_done={5} err='{6}'",
                    kind, sw.ElapsedMilliseconds, childPid, IsPidAlive(childPid), th5.IsAlive, File.Exists(step5Done), errMsg));
                Assert(firstErr != null
                    && errMsg.IndexOf("唤醒信号", StringComparison.Ordinal) >= 0
                    && errMsg.IndexOf(blockedFlag, StringComparison.OrdinalIgnoreCase) >= 0
                    && canceled
                    && childPid > 0 && !IsPidAlive(childPid)
                    && !th5.IsAlive
                    && !File.Exists(step5Done)
                    && !File.Exists(outMarker)
                    && sw.ElapsedMilliseconds < 10000,
                    "issue2_2c_signal_fail_" + kind + "_propagates_kills_child_bounded_no_done",
                    "wall=" + sw.ElapsedMilliseconds + "ms pid=" + childPid);
            }

            // --- Scenario 2D: User cancellation while Step 5 child is waiting on signal ---
            {
                string caseDir = Path.Combine(dir, "2d_user_cancel");
                Directory.CreateDirectory(caseDir);
                string flag = Path.Combine(caseDir, "bink_sw_go.flag");
                string outMarker = Path.Combine(caseDir, "never_written.txt");
                string step5Done = Path.Combine(caseDir, "step5.done");
                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                int childPid = 0;
                var waitingEv = new ManualResetEventSlim(false);
                var cpuDone = new ManualResetEventSlim(false);
                Action killAll = delegate { LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren); };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                var sw = Stopwatch.StartNew();
                var thCpu = new Thread(delegate() {
                    while (!canceled) Thread.Sleep(40);
                });
                var th5 = new Thread(delegate() {
                    try {
                        string doubleArgs = string.Format(CultureInfo.InvariantCulture,
                            "--step5-worker-double --mode cancel-wait --flag \"{0}\" --workers 3 --out \"{1}\"", flag, outMarker);
                        int rc = RunTrackedChildDouble(selfExe, doubleArgs, caseDir, procLock, activeJobs, activeChildren,
                            delegate { return canceled; }, killAll, out childPid, waitingEv);
                        if (rc != 0) throw new InvalidOperationException("double exit " + rc);
                        if (!canceled) File.WriteAllText(step5Done, "v3:s5:must-not-write", new UTF8Encoding(false));
                    } catch (Exception ex) {
                        recErr(ex);
                    }
                });
                var thUserCancel = new Thread(delegate() {
                    waitingEv.Wait(5000);
                    Thread.Sleep(80);
                    canceled = true;
                    killAll();
                });
                thCpu.Start();
                th5.Start();
                thUserCancel.Start();
                LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, flag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    null);
                thUserCancel.Join();
                sw.Stop();
                waitingEv.Dispose();
                cpuDone.Dispose();

                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [2D USER_CANCEL] wall={0}ms child_pid={1} alive={2} th5_alive={3} flag_exists={4} step5_done={5}",
                    sw.ElapsedMilliseconds, childPid, IsPidAlive(childPid), th5.IsAlive, File.Exists(flag), File.Exists(step5Done)));
                Assert(canceled && firstErr == null
                    && childPid > 0 && !IsPidAlive(childPid)
                    && !th5.IsAlive && !thCpu.IsAlive
                    && !File.Exists(flag)
                    && !File.Exists(step5Done)
                    && !File.Exists(outMarker)
                    && sw.ElapsedMilliseconds < 10000,
                    "issue2_2d_user_cancel_kills_waiting_child_bounded_no_done",
                    "wall=" + sw.ElapsedMilliseconds + "ms pid=" + childPid);
            }
        }

        // =========================================================================
        // CORE R48 REGRESSION GUARDRAILS (path guard, DLL sync, G6PR, tokens, vendor gate)
        // =========================================================================
        private static void TestCoreLauncherGuardrails(string workDir) {
            Console.WriteLine("=== [CORE] Path guard, DLL sync, G6PR footer, token isolation & vendor gate ===");
            string dir = Path.Combine(workDir, "core_guardrails");
            Directory.CreateDirectory(dir);

            string reason;
            Assert(LauncherForm.IsRiskyOutputLocation(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), out reason), "core_risky_desktop");
            Assert(LauncherForm.IsRiskyOutputLocation(@"C:\doomsday", out reason), "core_risky_system_drive");
            Assert(!LauncherForm.IsRiskyOutputLocation(@"E:\doomsday", out reason), "core_safe_non_system_E_drive");
            Assert(LauncherForm.IsPathOverlapping(@"E:\doomsday\src", @"E:\doomsday\src\out"), "core_overlap_child_rejected");
            Assert(!LauncherForm.IsPathOverlapping(@"E:\doomsday\src", @"E:\doomsday\src2"), "core_non_overlap_sibling_allowed");

            string pkgRoot = Path.Combine(dir, "pkg_root");
            string pkgAssets = Path.Combine(pkgRoot, "assets");
            string pkgD3d12 = Path.Combine(pkgRoot, "d3d12");
            string dstAssets = Path.Combine(dir, "dst_assets");
            Directory.CreateDirectory(pkgAssets);
            Directory.CreateDirectory(pkgD3d12);
            Directory.CreateDirectory(dstAssets);
            File.WriteAllText(Path.Combine(pkgAssets, "doomsday_native.dll"), "native_v1");
            File.WriteAllText(Path.Combine(pkgAssets, "doomsday_platform.dll"), "platform_v1");
            File.WriteAllText(Path.Combine(pkgD3d12, "D3D12Core.dll"), "agility_621_v1");
            int logs = 0;
            LauncherForm.SyncRuntimeDllsStatic(pkgAssets, dstAssets, delegate { logs++; });
            Assert(logs == 3 && File.Exists(Path.Combine(dstAssets, "d3d12", "D3D12Core.dll")), "core_dll_sync_initial_copy_with_agility");
            logs = 0;
            LauncherForm.SyncRuntimeDllsStatic(pkgAssets, dstAssets, delegate { logs++; });
            Assert(logs == 0, "core_dll_sync_idempotent");
            // Same-dir output (pkgAssets == dstAssets) must still sync d3d12\D3D12Core.dll into assets\d3d12\
            logs = 0;
            LauncherForm.SyncRuntimeDllsStatic(pkgAssets, pkgAssets, delegate { logs++; });
            Assert(logs == 1 && File.Exists(Path.Combine(pkgAssets, "d3d12", "D3D12Core.dll")), "core_dll_sync_same_dir_agility");
            // Missing d3d12\D3D12Core.dll must throw an explicit error
            string pkgMissingAgility = Path.Combine(dir, "pkg_missing_agility", "assets");
            Directory.CreateDirectory(pkgMissingAgility);
            File.WriteAllText(Path.Combine(pkgMissingAgility, "doomsday_native.dll"), "native_v1");
            File.WriteAllText(Path.Combine(pkgMissingAgility, "doomsday_platform.dll"), "platform_v1");
            bool threwMissingAgility = false;
            try {
                LauncherForm.SyncRuntimeDllsStatic(pkgMissingAgility, dstAssets, delegate { });
            } catch (InvalidOperationException ex) {
                threwMissingAgility = ex.Message.Contains(@"d3d12\D3D12Core.dll");
            }
            Assert(threwMissingAgility, "core_dll_sync_missing_agility_throws_clear_error");

            string rawRpf = Path.Combine(dir, "raw.rpf");
            File.WriteAllBytes(rawRpf, new byte[64]);
            Assert(!LauncherForm.HasG6prFooter(rawRpf), "core_g6pr_rejects_raw");
            byte[] g6prBytes = new byte[64];
            Encoding.ASCII.GetBytes("G6PRFT01").CopyTo(g6prBytes, 56);
            string cookedRpf = Path.Combine(dir, "cooked.rpf");
            File.WriteAllBytes(cookedRpf, g6prBytes);
            Assert(LauncherForm.HasG6prFooter(cookedRpf), "core_g6pr_accepts_footer");

            string effV; bool allowHw; int hwW, swW;
            LauncherForm.ResolveBinkHwGate("0x1002", null, 16, out effV, out allowHw, out hwW, out swW);
            Assert(allowHw && hwW == 2 && swW == 2, "core_bink_gate_amd_0x1002_d3d12_hw");
            LauncherForm.ResolveBinkHwGate("0x10de", null, 12, out effV, out allowHw, out hwW, out swW);
            Assert(allowHw && hwW == 2 && swW == 2, "core_bink_gate_nvidia_0x10de_d3d12_hw");
            LauncherForm.ResolveBinkHwGate("0x8086", null, 24, out effV, out allowHw, out hwW, out swW);
            Assert(allowHw && hwW == 2 && swW == 3, "core_bink_gate_intel_0x8086_d3d12_hw_24t");
            LauncherForm.ResolveBinkHwGate("0x10de", null, 6, out effV, out allowHw, out hwW, out swW);
            Assert(allowHw && hwW == 2 && swW == 1, "core_bink_gate_low_core_sw_cap_1");
            LauncherForm.ResolveBinkHwGate("0x1414", null, 16, out effV, out allowHw, out hwW, out swW);
            Assert(!allowHw && hwW == 0 && swW == 2, "core_bink_gate_warp_0x1414_sw_only");
            LauncherForm.ResolveBinkHwGate("0x10de", "off", 16, out effV, out allowHw, out hwW, out swW);
            Assert(!allowHw && hwW == 0 && effV == "off", "core_bink_gate_sim_override_off");

            string hybArgs = LauncherForm.BuildStep5BinkArgs(
                @"X:\src\exe", @"X:\src", @"Y:\out\movies_pc", @"Y:\out\tmp", 4, 2, @"Y:\out\bink_sw_go.flag");
            Assert(hybArgs.Contains("--hw-encoder auto") && hybArgs.Contains("--hw-workers 2")
                && hybArgs.Contains("--sw-below-normal") && hybArgs.Contains("--sw-start-flag"),
                "core_bink_hybrid_args_include_d3d12_auto_and_sw_below_normal");

            string pStep; long pDone, pTotal, pWd, pWt;
            Assert(LauncherForm.TryParseProgressLineStatic("@@PROGRESS step=movies done=12 total=789 work_done=142000 work_total=601518",
                    out pStep, out pDone, out pTotal, out pWd, out pWt)
                && pStep == "movies" && pDone == 12 && pTotal == 789 && pWd == 142000 && pWt == 601518,
                "core_progress_parse_weighted_work_units");
            Assert(LauncherForm.TryParseProgressLineStatic("@@PROGRESS step=rpf done=5 total=10",
                    out pStep, out pDone, out pTotal, out pWd, out pWt)
                && pStep == "rpf" && pDone == 5 && pTotal == 10 && pWd == 0 && pWt == 0,
                "core_progress_parse_legacy_unweighted");

            string s8 = LauncherForm.BuildStep8PsoArgs(@"Y:\a", @"Y:\a\shaders.rpf", @"X:\shaders.rpf", @"X:\exe", @"Y:\emb", 64, @"P:\m.gz", @"Y:\pso_cache_w64_v6.bin", @"Y:\pso.log", 8, true);
            Assert(s8.StartsWith("--prewarm-pso ", StringComparison.Ordinal)
                && s8.Contains("--cooked-shaders-rpf")
                && s8.Contains("--orig-shaders-rpf")
                && s8.Contains("--emb-dir")
                && s8.Contains("pso_cache_w64_v6.bin")
                && !s8.Contains("pso_prewarm_host")
                && !s8.Contains("--no-reexec"),
                "core_step8_pso_v6_real_exe_args");

            string s8sc = LauncherForm.BuildStep8SelfcheckArgs(@"Y:\a", @"Y:\a\shaders.rpf", @"X:\shaders.rpf", @"X:\exe", @"Y:\emb", 32, @"P:\m.gz", @"Y:\pso_cache_w32_v6.bin", @"Y:\pso_selfcheck_standalone.log", 40);
            Assert(s8sc.StartsWith("--prewarm-selfcheck ", StringComparison.Ordinal)
                && s8sc.Contains("--selfcheck-samples 40")
                && s8sc.Contains("pso_selfcheck_standalone.log")
                && !s8sc.Contains("--fresh"),
                "core_step8_standalone_selfcheck_args");

            const ulong GiB = 1024UL * 1024UL * 1024UL;
            Assert(LauncherForm.ComputePsoThreadsStatic(12, 5UL * GiB) == 2
                && LauncherForm.ComputePsoThreadsStatic(12, 8UL * GiB) == 4
                && LauncherForm.ComputePsoThreadsStatic(12, 12UL * GiB) == 6
                && LauncherForm.ComputePsoThreadsStatic(12, 20UL * GiB) == 12
                && LauncherForm.ComputePsoThreadsStatic(12, 0UL) == 6,
                "core_step8_ram_adaptive_pso_threads");

            Assert(LauncherForm.CanonicalizeToolShaForTokenStatic("rpf9_cooker.exe", LauncherForm.AgilityOnlyRebuildRpf9CookerSha256)
                    == LauncherForm.LegacyByteIdenticalRpf9CookerSha256
                && LauncherForm.CanonicalizeToolShaForTokenStatic("rpf9_cooker.exe", "OTHER_SHA") == "OTHER_SHA"
                && LauncherForm.CanonicalizeToolShaForTokenStatic("bink_cooker.exe", LauncherForm.AgilityOnlyRebuildRpf9CookerSha256)
                    == LauncherForm.AgilityOnlyRebuildRpf9CookerSha256
                && LauncherForm.CanonicalizeToolShaForTokenStatic("bink_cooker.exe", LauncherForm.D3d12HwRebuildBinkCookerSha256)
                    == LauncherForm.LegacyByteIdenticalBinkCookerSha256
                && LauncherForm.CanonicalizeToolShaForTokenStatic("bink_cooker.exe", "OTHER_BINK_SHA") == "OTHER_BINK_SHA",
                "core_rpf9_and_bink_token_equivalence");

            var prewarmEnv = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            var gameEnv = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            LauncherForm.ApplyGameDiagEnvStatic(delegate(string k, string v) { prewarmEnv[k] = v; }, @"Y:\a", @"Y:\b", true, "1920x1080", 0.07, false, @"Y:\sess");
            LauncherForm.ApplyGameDiagEnvStatic(delegate(string k, string v) { gameEnv[k] = v; }, @"Y:\a", @"Y:\b", false, "1920x1080", 0.07, false, @"Y:\sess");
            foreach (string sharedKey in new[] { "GTA6_ASSETS_DIR", "GTA6_BUILD_DIR", "GTA6_D3D12_DEBUG", "GTA6_CRASH_LOG", "GTA6_MINIDUMP", "GTA6_DRED", "GTA6_DIAG_HANG", "GTA6_DIAG_SYNC_RING", "GTA6_TDR_WAIT_MS", "GTA6_LOG_PSO_COMPILE" }) {
                Assert(prewarmEnv.ContainsKey(sharedKey) && gameEnv.ContainsKey(sharedKey) && prewarmEnv[sharedKey] == gameEnv[sharedKey],
                    "core_step8_diag_env_parity_" + sharedKey);
            }
            Assert(prewarmEnv["GTA6_USER_MARK"] == "0" && prewarmEnv["GTA6_STUTTER_LOG"] == "0" && prewarmEnv["GTA6_RECORD_PSO_MANIFEST"] == "0"
                && !prewarmEnv.ContainsKey("GTA6_USER_MARK_DIR") && !prewarmEnv.ContainsKey("GTA6_DISPLAY_MODE"),
                "core_step8_prewarm_env_isolated");
            Assert(gameEnv["GTA6_USER_MARK"] == "1" && gameEnv["GTA6_USER_MARK_DIR"] == @"Y:\sess" && gameEnv["GTA6_STUTTER_LOG"] == "1",
                "core_step8_game_env_full");

            string tok8a = LauncherForm.ComputeStepTokenStatic(8, "in", 32, "r", "b", "s", "d", "p", "coreA", "man", "cpu", "10de:2783", "0020", "sh", "e0", "e1");
            string tok8b = LauncherForm.ComputeStepTokenStatic(8, "in", 32, "r", "b", "s", "d", "p", "coreB", "man", "cpu", "10de:2783", "0020", "sh", "e0", "e1");
            Assert(tok8a.StartsWith("v4-ingame:s8:", StringComparison.Ordinal) && tok8a != tok8b,
                "core_step8_token_v4_ingame_and_agility_bound");

            string fbDir = Path.Combine(dir, "fb_prewarm_logs");
            Directory.CreateDirectory(fbDir);
            File.WriteAllText(Path.Combine(fbDir, "launcher.log"), "launcher\n", new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(fbDir, "doomsday_native_prewarm.log"), "prewarm native\n", new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(fbDir, "doomsday_native_selfcheck.log"), "selfcheck native\n", new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(fbDir, "pso_prewarm.log"), "PREWARM v6 DONE\n", new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(fbDir, "pso_selfcheck_standalone.log"), "PREWARM_SELFCHECK_VERDICT mode=standalone verdict=PASS_FAST\n", new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(fbDir, "env_snapshot_prewarm-20261222-235959-1234.txt"), "Mode : prewarm\n", new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(fbDir, "env_snapshot_selfcheck-20261222-235959-5678.txt"), "Mode : prewarm-selfcheck\n", new UTF8Encoding(false));
            string fbZip = Path.Combine(dir, "fb_prewarm_test.zip");
            int fbCount = LauncherForm.ExportFeedbackZipFiles(fbDir, fbZip, false, null, null);
            Assert(fbCount == 7 && File.Exists(fbZip), "core_step8_feedback_packs_prewarm_logs_count");
            using (var za = ZipFile.OpenRead(fbZip)) {
                Assert(za.GetEntry("doomsday_native_prewarm.log") != null
                    && za.GetEntry("doomsday_native_selfcheck.log") != null
                    && za.GetEntry("pso_prewarm.log") != null
                    && za.GetEntry("pso_selfcheck_standalone.log") != null
                    && za.GetEntry("env_snapshot_prewarm-20261222-235959-1234.txt") != null
                    && za.GetEntry("env_snapshot_selfcheck-20261222-235959-5678.txt") != null,
                    "core_step8_feedback_packs_prewarm_log_entries");
            }

            // Verify feedback zip automatically packs F9 gpu_pass_top.txt, frame.png, clip.mp4,
            // and auto_lowfps_*.txt while honoring the 80 MiB media budget.
            string fbMediaDir = Path.Combine(dir, "fb_media_marks");
            string sessDir = Path.Combine(fbMediaDir, "playtests", "session_20261223_160000");
            string m1Dir = Path.Combine(sessDir, "mark_001_t10.0s_f100");
            string m2Dir = Path.Combine(sessDir, "mark_002_t20.0s_f200");
            Directory.CreateDirectory(m1Dir);
            Directory.CreateDirectory(m2Dir);
            File.WriteAllText(Path.Combine(fbMediaDir, "launcher.log"), "ok\n", new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(sessDir, "auto_lowfps_01_t45s_gpu_pass_top.txt"), "AUTO_LOW_FPS\n", new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(m1Dir, "mark.json"), "{}\n", new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(m1Dir, "gpu_pass_top.txt"), "PASS TOP 1\n", new UTF8Encoding(false));
            File.WriteAllBytes(Path.Combine(m1Dir, "frame.png"), new byte[1024]);
            File.WriteAllBytes(Path.Combine(m1Dir, "clip.mp4"), new byte[4096]);
            File.WriteAllText(Path.Combine(m2Dir, "mark.json"), "{}\n", new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(m2Dir, "gpu_pass_top.txt"), "PASS TOP 2\n", new UTF8Encoding(false));
            File.WriteAllBytes(Path.Combine(m2Dir, "frame.png"), new byte[2048]);
            File.WriteAllBytes(Path.Combine(m2Dir, "clip.mp4"), new byte[8192]);
            Directory.SetLastWriteTimeUtc(m1Dir, new DateTime(2026, 12, 23, 16, 1, 0, DateTimeKind.Utc));
            Directory.SetLastWriteTimeUtc(m2Dir, new DateTime(2026, 12, 23, 16, 2, 0, DateTimeKind.Utc));
            string fbMediaZip = Path.Combine(dir, "fb_media_test.zip");
            int fbMediaCount = LauncherForm.ExportFeedbackZipFiles(fbMediaDir, fbMediaZip, false, null, null);
            Assert(fbMediaCount == 10 && File.Exists(fbMediaZip),
                "core_feedback_packs_f9_media_and_pass_top_count",
                "count=" + fbMediaCount);
            using (var za = ZipFile.OpenRead(fbMediaZip)) {
                Assert(za.GetEntry("marks/session_20261223_160000/auto_lowfps_01_t45s_gpu_pass_top.txt") != null
                    && za.GetEntry("marks/session_20261223_160000/mark_002_t20.0s_f200/gpu_pass_top.txt") != null
                    && za.GetEntry("marks/session_20261223_160000/mark_002_t20.0s_f200/frame.png") != null
                    && za.GetEntry("marks/session_20261223_160000/mark_002_t20.0s_f200/clip.mp4") != null
                    && za.GetEntry("marks/session_20261223_160000/mark_001_t10.0s_f100/frame.png") != null
                    && za.GetEntry("marks/session_20261223_160000/mark_001_t10.0s_f100/clip.mp4") != null,
                    "core_feedback_packs_f9_media_and_pass_top_entries");
            }
        }

        private static string outcomeOrTag(string msg) {
            if (string.IsNullOrEmpty(msg)) return "empty";
            if (msg.Contains("退出码 0 结束")) return "skip_exited_rc0";
            if (msg.Contains("已非零退出")) return "skip_exited_nonzero";
            if (msg.Contains("已唤醒")) return "published";
            if (msg.Contains("发布失败")) return "publish_failed";
            return msg;
        }

        // =========================================================================
        // R50/R51 DETERMINISTIC COORDINATION REGRESSIONS: Step 5 process lifecycle vs wake-signal
        // Zero fixed-sleep luck: all orderings are enforced by ManualResetEventSlim barriers.
        // =========================================================================
        private static void TestR50Step5EarlySuccessAndInterleaving(string workDir) {
            Console.WriteLine("=== [R50] Step 5 early-success, finalizing window & adjacent interleavings ===");
            string selfExe = typeof(LauncherRegressionTests).Assembly.Location;
            string dir = Path.Combine(workDir, "r50_step5_coordination");
            if (Directory.Exists(dir)) Directory.Delete(dir, true);
            Directory.CreateDirectory(dir);

            // --- R50-A: Video exits 0, writes step5.done, th5 terminates BEFORE CPU lane finishes; flag path is a directory ---
            {
                string caseDir = Path.Combine(dir, "50a_video_exited_before_cpu");
                Directory.CreateDirectory(caseDir);
                string blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                Directory.CreateDirectory(blockedFlag);
                string step5Done = Path.Combine(caseDir, "step5.done");
                string outMarker = Path.Combine(caseDir, "immediate_ok.txt");

                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                bool cancelCalled = false;
                int publishCalls = 0;
                int childPid = 0;
                int childRc = -1;
                var gate = new VerifiedGate();
                gate.MarkAllDone();
                var signalState = new LauncherForm.Step5SignalState();
                var cpuDone = new ManualResetEventSlim(false);
                var th5FinishedEv = new ManualResetEventSlim(false);

                Action killAll = delegate {
                    cancelCalled = true;
                    LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren);
                };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                var sw = Stopwatch.StartNew();
                var th5 = new Thread(delegate() {
                    try {
                        string doubleArgs = string.Format(CultureInfo.InvariantCulture,
                            "--step5-worker-double --mode immediate-ok --out \"{0}\"", outMarker);
                        childRc = RunTrackedChildDouble(selfExe, doubleArgs, caseDir, procLock, activeJobs, activeChildren,
                            delegate { return canceled; }, killAll, out childPid, null, signalState);
                        if (childRc != 0) throw new InvalidOperationException("double rc=" + childRc);
                        if (!signalState.TryMarkToolSucceeded(delegate { return canceled; })) {
                            throw new OperationCanceledException();
                        }
                        gate.WaitForAll(delegate { return canceled; });
                        if (!LauncherForm.TryFinalizeStep5CheckpointStatic(
                            signalState,
                            delegate { return canceled; },
                            delegate { lock (errLock) { return firstErr; } },
                            delegate { File.WriteAllText(step5Done, "v3:s5:ok-50a", new UTF8Encoding(false)); })) {
                            throw new OperationCanceledException();
                        }
                    } catch (Exception ex) {
                        signalState.MarkFailedOrCanceled();
                        recErr(ex);
                    } finally {
                        th5FinishedEv.Set();
                    }
                });

                var thCpu = new Thread(delegate() {
                    th5FinishedEv.Wait(5000);
                    // Wait until th5 OS thread genuinely exited so video_alive_before == False
                    th5.Join(5000);
                });

                th5.Start();
                thCpu.Start();
                thCpu.Join();
                bool videoAliveBefore = th5.IsAlive;

                LauncherForm.Step5WakeOutcome outcome = LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread>(),
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, blockedFlag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    null,
                    signalState,
                    delegate(string p) {
                        Interlocked.Increment(ref publishCalls);
                        LauncherForm.PublishSwStartFlagOrFail(p);
                    });

                bool nextStepAllowed = (firstErr == null && !canceled);
                sw.Stop();
                cpuDone.Dispose();
                th5FinishedEv.Dispose();

                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [50A VIDEO_EXITED_EARLY] wall={0}ms video_alive_before={1} outcome={2} publish_calls={3} cancel_called={4} child_pid={5} child_rc={6} alive={7} step5_done={8} next_ok={9} err={10}",
                    sw.ElapsedMilliseconds, videoAliveBefore, outcome, publishCalls, cancelCalled,
                    childPid, childRc, IsPidAlive(childPid), File.Exists(step5Done), nextStepAllowed,
                    firstErr == null ? "none" : firstErr.Message));

                Assert(!videoAliveBefore
                    && outcome == LauncherForm.Step5WakeOutcome.SkippedToolAlreadySucceeded
                    && publishCalls == 0
                    && firstErr == null && !canceled && !cancelCalled
                    && childRc == 0 && !IsPidAlive(childPid)
                    && File.Exists(step5Done) && File.ReadAllText(step5Done, Encoding.UTF8) == "v3:s5:ok-50a"
                    && nextStepAllowed,
                    "r50_50a_video_exited_early_skips_obstructed_signal_preserves_done",
                    "wall=" + sw.ElapsedMilliseconds + "ms outcome=" + outcome);
            }

            // --- R50-B: Tool returned 0 & marked succeeded, th5 STILL ALIVE finalizing (waiting gate/checkpoint); flag path is a directory ---
            {
                string caseDir = Path.Combine(dir, "50b_tool_done_th5_finalizing");
                Directory.CreateDirectory(caseDir);
                string blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                Directory.CreateDirectory(blockedFlag);
                string step5Done = Path.Combine(caseDir, "step5.done");
                string outMarker = Path.Combine(caseDir, "immediate_ok.txt");

                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                bool cancelCalled = false;
                int publishCalls = 0;
                int childPid = 0;
                int childRc = -1;
                bool th5AliveAtDecision = false;
                var gate = new VerifiedGate();
                var signalState = new LauncherForm.Step5SignalState();
                var cpuDone = new ManualResetEventSlim(false);
                var toolMarkedEv = new ManualResetEventSlim(false);
                var allowFinalizeEv = new ManualResetEventSlim(false);

                Action killAll = delegate {
                    cancelCalled = true;
                    allowFinalizeEv.Set();
                    LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren);
                };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                var sw = Stopwatch.StartNew();
                var th5 = new Thread(delegate() {
                    try {
                        string doubleArgs = string.Format(CultureInfo.InvariantCulture,
                            "--step5-worker-double --mode immediate-ok --out \"{0}\"", outMarker);
                        childRc = RunTrackedChildDouble(selfExe, doubleArgs, caseDir, procLock, activeJobs, activeChildren,
                            delegate { return canceled; }, killAll, out childPid, null, signalState);
                        if (childRc != 0) throw new InvalidOperationException("double rc=" + childRc);
                        if (!signalState.TryMarkToolSucceeded(delegate { return canceled; })) {
                            throw new OperationCanceledException();
                        }
                        toolMarkedEv.Set();
                        // Stay deterministically alive inside finalization until Coordinator completes wake decision
                        allowFinalizeEv.Wait(5000);
                        gate.WaitForAll(delegate { return canceled; });
                        if (!LauncherForm.TryFinalizeStep5CheckpointStatic(
                            signalState,
                            delegate { return canceled; },
                            delegate { lock (errLock) { return firstErr; } },
                            delegate { File.WriteAllText(step5Done, "v3:s5:ok-50b", new UTF8Encoding(false)); })) {
                            throw new OperationCanceledException();
                        }
                    } catch (Exception ex) {
                        signalState.MarkFailedOrCanceled();
                        recErr(ex);
                    }
                });

                var thCpu = new Thread(delegate() {
                    toolMarkedEv.Wait(5000);
                    gate.MarkAllDone();
                });

                th5.Start();
                thCpu.Start();

                LauncherForm.Step5WakeOutcome outcome = LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, blockedFlag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    delegate(string msg) {
                        if (msg != null && msg.Contains("无需再发布")) {
                            th5AliveAtDecision = th5.IsAlive;
                            allowFinalizeEv.Set();
                        }
                    },
                    signalState,
                    delegate(string p) {
                        Interlocked.Increment(ref publishCalls);
                        LauncherForm.PublishSwStartFlagOrFail(p);
                    });

                bool nextStepAllowed = (firstErr == null && !canceled);
                sw.Stop();
                cpuDone.Dispose();
                toolMarkedEv.Dispose();
                allowFinalizeEv.Dispose();

                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [50B TOOL_DONE_FINALIZING] wall={0}ms th5_alive_at_decision={1} outcome={2} publish_calls={3} cancel_called={4} th5_alive_after={5} step5_done={6} next_ok={7}",
                    sw.ElapsedMilliseconds, th5AliveAtDecision, outcome, publishCalls, cancelCalled,
                    th5.IsAlive, File.Exists(step5Done), nextStepAllowed));

                Assert(th5AliveAtDecision
                    && outcome == LauncherForm.Step5WakeOutcome.SkippedToolAlreadySucceeded
                    && publishCalls == 0
                    && firstErr == null && !canceled && !cancelCalled
                    && !th5.IsAlive && !IsPidAlive(childPid)
                    && File.Exists(step5Done) && File.ReadAllText(step5Done, Encoding.UTF8) == "v3:s5:ok-50b"
                    && nextStepAllowed,
                    "r50_50b_tool_done_while_th5_still_finalizing_skips_signal_and_persists_done",
                    "wall=" + sw.ElapsedMilliseconds + "ms th5_alive_at_decision=" + th5AliveAtDecision);
            }

            // --- R50-C1: Adjacent interleaving #1 — tool marks succeeded immediately before Coordinator enters wake decision ---
            {
                string caseDir = Path.Combine(dir, "50c1_interleave_tool_wins");
                Directory.CreateDirectory(caseDir);
                string blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                Directory.CreateDirectory(blockedFlag);
                string step5Done = Path.Combine(caseDir, "step5.done");

                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                bool cancelCalled = false;
                int publishCalls = 0;
                int childPid = 0;
                var signalState = new LauncherForm.Step5SignalState();
                var cpuDone = new ManualResetEventSlim(false);
                var childExitedEv = new ManualResetEventSlim(false);
                var allowMarkEv = new ManualResetEventSlim(false);
                var markedEv = new ManualResetEventSlim(false);

                Action killAll = delegate {
                    cancelCalled = true;
                    allowMarkEv.Set();
                    LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren);
                };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                var sw = Stopwatch.StartNew();
                var th5 = new Thread(delegate() {
                    try {
                        int rc = RunTrackedChildDouble(selfExe, "--step5-worker-double --mode immediate-ok", caseDir,
                            procLock, activeJobs, activeChildren, delegate { return canceled; }, killAll, out childPid, null, signalState);
                        if (rc != 0) throw new InvalidOperationException("rc=" + rc);
                        childExitedEv.Set();
                        allowMarkEv.Wait(5000);
                        bool ok = signalState.TryMarkToolSucceeded(delegate { return canceled; });
                        markedEv.Set();
                        if (!ok) throw new OperationCanceledException();
                        if (!LauncherForm.TryFinalizeStep5CheckpointStatic(
                            signalState,
                            delegate { return canceled; },
                            delegate { lock (errLock) { return firstErr; } },
                            delegate { File.WriteAllText(step5Done, "v3:s5:ok-50c1", new UTF8Encoding(false)); })) {
                            throw new OperationCanceledException();
                        }
                    } catch (Exception ex) {
                        signalState.MarkFailedOrCanceled();
                        recErr(ex);
                    }
                });

                var thCpu = new Thread(delegate() {
                    childExitedEv.Wait(5000);
                    allowMarkEv.Set();
                    markedEv.Wait(5000);
                });

                th5.Start();
                thCpu.Start();

                LauncherForm.Step5WakeOutcome outcome = LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, blockedFlag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    null,
                    signalState,
                    delegate(string p) {
                        Interlocked.Increment(ref publishCalls);
                        LauncherForm.PublishSwStartFlagOrFail(p);
                    });
                sw.Stop();
                cpuDone.Dispose();
                childExitedEv.Dispose();
                allowMarkEv.Dispose();
                markedEv.Dispose();

                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [50C1 INTERLEAVE_TOOL_WINS] wall={0}ms outcome={1} publish_calls={2} cancel_called={3} step5_done={4} err={5}",
                    sw.ElapsedMilliseconds, outcome, publishCalls, cancelCalled, File.Exists(step5Done),
                    firstErr == null ? "none" : firstErr.Message));
                Assert(outcome == LauncherForm.Step5WakeOutcome.SkippedToolAlreadySucceeded
                    && publishCalls == 0 && firstErr == null && !canceled && !cancelCalled
                    && File.Exists(step5Done) && !th5.IsAlive,
                    "r50_50c1_adjacent_interleave_tool_wins_consistent_success",
                    "wall=" + sw.ElapsedMilliseconds + "ms");
            }

            // --- R51 CORRECTED 50C2a & 50C2b: Real child already exited rc=0, success registration DELAYED ---
            // Tests BOTH real post-exit windows using production RunTrackedProcessWithLifecycleStatic + Step5SignalState:
            //   50C2a: paused AFTER proc.WaitForExit() and BEFORE DetachAndCaptureProcessExit / proc.Dispose() (stats/logging window)
            //   50C2b: paused AFTER DetachAndCaptureProcessExit / proc.Dispose() and BEFORE TryMarkToolSucceeded (SetProgress/return window)
            // NEVER waits on publishAction (correct implementation MUST NOT call publish); any event wait timeout FAILS the test.
            string[] delayWindows = new string[] { "before_detach_live_handle", "after_detach_disposed_handle" };
            foreach (string window in delayWindows) {
                string caseDir = Path.Combine(dir, "50c2_" + window);
                Directory.CreateDirectory(caseDir);
                string blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                Directory.CreateDirectory(blockedFlag);
                string step5Done = Path.Combine(caseDir, "step5.done");

                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                bool cancelCalled = false;
                int publishCalls = 0;
                int childPid = 0;
                int childRc = -1;
                bool markResult = false;
                bool waitTimedOut = false;
                var gate = new VerifiedGate();
                var signalState = new LauncherForm.Step5SignalState();
                var cpuDone = new ManualResetEventSlim(false);
                var childExitedEv = new ManualResetEventSlim(false);
                var afterCoordEv = new ManualResetEventSlim(false);
                var order = new List<string>();
                var orderLock = new object();
                Action<string> recOrder = delegate(string ev) { lock (orderLock) { order.Add(ev); } };

                Action killAll = delegate {
                    cancelCalled = true;
                    afterCoordEv.Set();
                    LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren);
                };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                Action pauseBeforeDetach = null;
                if (window == "before_detach_live_handle") {
                    pauseBeforeDetach = delegate {
                        recOrder("1:child_exited_rc0_before_detach");
                        childExitedEv.Set();
                        if (!afterCoordEv.Wait(5000)) {
                            waitTimedOut = true;
                            throw new TimeoutException("50C2a timed out waiting for coordinator skip decision");
                        }
                    };
                }

                var sw = Stopwatch.StartNew();
                var th5 = new Thread(delegate() {
                    try {
                        childRc = RunTrackedChildDouble(selfExe, "--step5-worker-double --mode immediate-ok", caseDir,
                            procLock, activeJobs, activeChildren, delegate { return canceled; }, killAll, out childPid,
                            null, signalState, pauseBeforeDetach);
                        if (childRc != 0) throw new InvalidOperationException("rc=" + childRc);
                        if (window == "after_detach_disposed_handle") {
                            recOrder("1:child_exited_and_disposed_rc0");
                            childExitedEv.Set();
                            if (!afterCoordEv.Wait(5000)) {
                                waitTimedOut = true;
                                throw new TimeoutException("50C2b timed out waiting for coordinator skip decision");
                            }
                        }
                        markResult = signalState.TryMarkToolSucceeded(delegate { return canceled; });
                        recOrder("3:try_mark_ok=" + markResult);
                        if (!markResult) throw new OperationCanceledException();
                        gate.WaitForAll(delegate { return canceled; });
                        if (!LauncherForm.TryFinalizeStep5CheckpointStatic(
                            signalState,
                            delegate { return canceled; },
                            delegate { lock (errLock) { return firstErr; } },
                            delegate {
                                File.WriteAllText(step5Done, "v3:s5:ok-" + window, new UTF8Encoding(false));
                                recOrder("4:step5_done_written");
                            })) {
                            throw new OperationCanceledException();
                        }
                    } catch (Exception ex) {
                        signalState.MarkFailedOrCanceled();
                        recErr(ex);
                    }
                });

                var thCpu = new Thread(delegate() {
                    if (!childExitedEv.Wait(5000)) {
                        waitTimedOut = true;
                        throw new TimeoutException("50C2 thCpu timed out waiting for childExitedEv");
                    }
                    gate.MarkAllDone();
                });

                th5.Start();
                thCpu.Start();

                LauncherForm.Step5WakeOutcome outcome = LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, blockedFlag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    delegate(string msg) {
                        recOrder("2:coord_decision:" + outcomeOrTag(msg));
                        afterCoordEv.Set();
                    },
                    signalState,
                    delegate(string p) {
                        Interlocked.Increment(ref publishCalls);
                        recOrder("2:UNEXPECTED_PUBLISH_CALLED");
                        LauncherForm.PublishSwStartFlagOrFail(p);
                    });

                bool nextStepAllowed = (firstErr == null && !canceled);
                sw.Stop();
                cpuDone.Dispose();
                childExitedEv.Dispose();
                afterCoordEv.Dispose();

                string orderStr = string.Join(" -> ", order.ToArray());
                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [50C2:{0}] wall={1}ms child_pid={2} child_rc={3} outcome={4} publish_calls={5} mark_ok={6} cancel_called={7} step5_done={8} next_ok={9} timeout={10} err={11} order=[{12}]",
                    window, sw.ElapsedMilliseconds, childPid, childRc, outcome, publishCalls, markResult,
                    cancelCalled, File.Exists(step5Done), nextStepAllowed, waitTimedOut,
                    firstErr == null ? "none" : firstErr.Message, orderStr));
                Assert(!waitTimedOut
                    && childRc == 0
                    && outcome == LauncherForm.Step5WakeOutcome.SkippedProcessExitedZero
                    && publishCalls == 0
                    && markResult
                    && firstErr == null && !canceled && !cancelCalled
                    && File.Exists(step5Done) && File.ReadAllText(step5Done, Encoding.UTF8) == "v3:s5:ok-" + window
                    && nextStepAllowed
                    && !th5.IsAlive && !IsPidAlive(childPid)
                    && order.Count == 4 && order[0].StartsWith("1:") && order[1].StartsWith("2:") && order[2] == "3:try_mark_ok=True" && order[3] == "4:step5_done_written",
                    "r51_50c2_" + window + "_exited_rc0_skips_publish_and_persists_done",
                    "wall=" + sw.ElapsedMilliseconds + "ms outcome=" + outcome);
            }

            // --- R51 50C3: Real child exited NON-ZERO (rc=7), error registration DELAYED -> must NOT publish/overwrite real error ---
            {
                string caseDir = Path.Combine(dir, "50c3_delayed_nonzero_exit");
                Directory.CreateDirectory(caseDir);
                string blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                Directory.CreateDirectory(blockedFlag);
                string step5Done = Path.Combine(caseDir, "step5.done");

                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                bool cancelCalled = false;
                int publishCalls = 0;
                int childPid = 0;
                int childRc = -1;
                bool waitTimedOut = false;
                var signalState = new LauncherForm.Step5SignalState();
                var cpuDone = new ManualResetEventSlim(false);
                var childExitedEv = new ManualResetEventSlim(false);
                var afterCoordEv = new ManualResetEventSlim(false);
                var order = new List<string>();
                var orderLock = new object();
                Action<string> recOrder = delegate(string ev) { lock (orderLock) { order.Add(ev); } };

                Action killAll = delegate {
                    cancelCalled = true;
                    afterCoordEv.Set();
                    LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren);
                };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                var sw = Stopwatch.StartNew();
                var th5 = new Thread(delegate() {
                    try {
                        childRc = RunTrackedChildDouble(selfExe, "--step5-worker-double --mode fail-fast", caseDir,
                            procLock, activeJobs, activeChildren, delegate { return canceled; }, killAll, out childPid,
                            null, signalState, delegate {
                                recOrder("1:child_exited_rc7_before_detach");
                                childExitedEv.Set();
                                if (!afterCoordEv.Wait(5000)) {
                                    waitTimedOut = true;
                                    throw new TimeoutException("50C3 timed out waiting for coordinator skip decision");
                                }
                            });
                        if (childRc != 0) {
                            recOrder("3:th5_throwing_real_rc_" + childRc);
                            throw new InvalidOperationException("BINK_FAIL_RC_" + childRc);
                        }
                        if (!signalState.TryMarkToolSucceeded(delegate { return canceled; })) throw new OperationCanceledException();
                        LauncherForm.TryFinalizeStep5CheckpointStatic(signalState, delegate { return canceled; },
                            delegate { lock (errLock) { return firstErr; } },
                            delegate { File.WriteAllText(step5Done, "v3:s5:must-not-write", new UTF8Encoding(false)); });
                    } catch (Exception ex) {
                        signalState.MarkFailedOrCanceled();
                        recErr(ex);
                    }
                });
                var thCpu = new Thread(delegate() {
                    if (!childExitedEv.Wait(5000)) {
                        waitTimedOut = true;
                        throw new TimeoutException("50C3 thCpu timed out waiting for childExitedEv");
                    }
                });

                th5.Start();
                thCpu.Start();
                LauncherForm.Step5WakeOutcome outcome = LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, blockedFlag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    delegate(string msg) {
                        recOrder("2:coord_decision:" + outcomeOrTag(msg));
                        afterCoordEv.Set();
                    },
                    signalState,
                    delegate(string p) {
                        Interlocked.Increment(ref publishCalls);
                        recOrder("2:UNEXPECTED_PUBLISH_CALLED");
                        LauncherForm.PublishSwStartFlagOrFail(p);
                    });
                sw.Stop();
                cpuDone.Dispose();
                childExitedEv.Dispose();
                afterCoordEv.Dispose();

                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [50C3 DELAYED_NONZERO] wall={0}ms child_pid={1} child_rc={2} outcome={3} publish_calls={4} cancel_called={5} step5_done={6} timeout={7} first_err='{8}' order=[{9}]",
                    sw.ElapsedMilliseconds, childPid, childRc, outcome, publishCalls, cancelCalled, File.Exists(step5Done),
                    waitTimedOut, firstErr == null ? "none" : firstErr.Message, string.Join(" -> ", order.ToArray())));
                Assert(!waitTimedOut
                    && childRc == 7
                    && outcome == LauncherForm.Step5WakeOutcome.SkippedProcessExitedNonZero
                    && publishCalls == 0
                    && firstErr != null && firstErr.Message == "BINK_FAIL_RC_7"
                    && !File.Exists(step5Done)
                    && !th5.IsAlive && !IsPidAlive(childPid),
                    "r51_50c3_delayed_nonzero_exit_preserves_real_tool_error_without_signal_overwrite",
                    "wall=" + sw.ElapsedMilliseconds + "ms");
            }

            // --- R51 50C4: Safety guard — unstarted process or released/unknown handle NEVER guessed as rc=0 ---
            {
                string caseDir = Path.Combine(dir, "50c4_unknown_exit_never_guessed_ok");
                Directory.CreateDirectory(caseDir);
                string blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                Directory.CreateDirectory(blockedFlag);

                // Subcase A: tool not started yet (no attached process, no observed exit)
                var unstarted = new LauncherForm.Step5SignalState();
                int unstartedRc;
                Exception pubErrA;
                int pubCallsA = 0;
                LauncherForm.Step5WakeOutcome outA = unstarted.TryPublishWakeSignalIfNeeded(
                    blockedFlag,
                    delegate { return false; },
                    delegate { return null; },
                    delegate(string p) { pubCallsA++; LauncherForm.PublishSwStartFlagOrFail(p); },
                    out pubErrA);
                Assert(!unstarted.TryGetObservedExitCode(out unstartedRc)
                    && outA == LauncherForm.Step5WakeOutcome.PublishFailed
                    && pubCallsA == 1 && pubErrA is IOException,
                    "r51_50c4a_unstarted_process_never_guessed_success",
                    "outcome=" + outA);

                // Subcase B: externally disposed/unstarted Process passed to AttachLiveProcess -> exit code unknown -> NEVER guessed as 0
                var disposedState = new LauncherForm.Step5SignalState();
                var dummyProc = new Process();
                bool attachedDummy = disposedState.AttachLiveProcess(dummyProc);
                dummyProc.Dispose();
                int disposedRc;
                Exception pubErrB;
                int pubCallsB = 0;
                LauncherForm.Step5WakeOutcome outB = disposedState.TryPublishWakeSignalIfNeeded(
                    blockedFlag,
                    delegate { return false; },
                    delegate { return null; },
                    delegate(string p) { pubCallsB++; LauncherForm.PublishSwStartFlagOrFail(p); },
                    out pubErrB);
                Assert(!attachedDummy && !disposedState.TryGetObservedExitCode(out disposedRc)
                    && outB == LauncherForm.Step5WakeOutcome.PublishFailed
                    && pubCallsB == 1 && pubErrB is IOException,
                    "r51_50c4b_disposed_unknown_handle_never_guessed_success",
                    "outcome=" + outB);

                // Subcase C: live running child attached, then detached BEFORE it exited (handle released without observing exit) -> NEVER guessed as 0
                var releasedEarlyState = new LauncherForm.Step5SignalState();
                var psiLive = LauncherForm.CreateToolStartInfoStatic(
                    selfExe,
                    string.Format(CultureInfo.InvariantCulture, "--step5-worker-double --mode hybrid-wait --flag \"{0}\" --workers 1", blockedFlag),
                    caseDir, null, null, null);
                int livePid = 0;
                bool attachedLive = false;
                bool capturedBeforeExit = true;
                int releasedRc;
                Exception pubErrC = null;
                int pubCallsC = 0;
                LauncherForm.Step5WakeOutcome outC = LauncherForm.Step5WakeOutcome.SkippedNoSignalConfigured;
                using (var liveProc = Process.Start(psiLive)) {
                    try {
                        livePid = liveProc.Id;
                        attachedLive = releasedEarlyState.AttachLiveProcess(liveProc);
                        // Detach while child is STILL running (blocked on directory collision)
                        capturedBeforeExit = releasedEarlyState.DetachAndCaptureProcessExit(liveProc);
                        outC = releasedEarlyState.TryPublishWakeSignalIfNeeded(
                            blockedFlag,
                            delegate { return false; },
                            delegate { return null; },
                            delegate(string p) { pubCallsC++; LauncherForm.PublishSwStartFlagOrFail(p); },
                            out pubErrC);
                    } finally {
                        try { if (!liveProc.HasExited) liveProc.Kill(); } catch { }
                        try { liveProc.WaitForExit(3000); } catch { }
                    }
                }
                Assert(attachedLive && !capturedBeforeExit
                    && !releasedEarlyState.TryGetObservedExitCode(out releasedRc)
                    && outC == LauncherForm.Step5WakeOutcome.PublishFailed
                    && pubCallsC == 1 && pubErrC is IOException
                    && livePid > 0 && !IsPidAlive(livePid),
                    "r51_50c4c_handle_released_while_running_never_guessed_success",
                    "outcome=" + outC + " pid=" + livePid);
            }

            // --- R50-D: Video genuinely waiting on signal (live attached process, HasExited==False) + directory collision -> must fail, kill child, no step5.done ---
            {
                string caseDir = Path.Combine(dir, "50d_waiting_dir_collision");
                Directory.CreateDirectory(caseDir);
                string blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                Directory.CreateDirectory(blockedFlag);
                string step5Done = Path.Combine(caseDir, "step5.done");

                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                bool cancelCalled = false;
                int childPid = 0;
                var signalState = new LauncherForm.Step5SignalState();
                var waitingEv = new ManualResetEventSlim(false);
                var cpuDone = new ManualResetEventSlim(false);

                Action killAll = delegate {
                    cancelCalled = true;
                    LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren);
                };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                var sw = Stopwatch.StartNew();
                var th5 = new Thread(delegate() {
                    try {
                        string doubleArgs = string.Format(CultureInfo.InvariantCulture,
                            "--step5-worker-double --mode hybrid-wait --flag \"{0}\" --workers 3", blockedFlag);
                        int rc = RunTrackedChildDouble(selfExe, doubleArgs, caseDir, procLock, activeJobs, activeChildren,
                            delegate { return canceled; }, killAll, out childPid, waitingEv, signalState);
                        if (rc != 0) throw new InvalidOperationException("rc=" + rc);
                        if (!signalState.TryMarkToolSucceeded(delegate { return canceled; })) throw new OperationCanceledException();
                        LauncherForm.TryFinalizeStep5CheckpointStatic(signalState, delegate { return canceled; },
                            delegate { lock (errLock) { return firstErr; } },
                            delegate { File.WriteAllText(step5Done, "v3:s5:must-not-write", new UTF8Encoding(false)); });
                    } catch (Exception ex) {
                        signalState.MarkFailedOrCanceled();
                        recErr(ex);
                    }
                });
                var thCpu = new Thread(delegate() {
                    waitingEv.Wait(5000);
                });

                th5.Start();
                thCpu.Start();
                LauncherForm.Step5WakeOutcome outcome = LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, blockedFlag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    null,
                    signalState,
                    null);
                sw.Stop();
                waitingEv.Dispose();
                cpuDone.Dispose();

                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [50D WAITING_DIR_COLLISION] wall={0}ms outcome={1} child_pid={2} alive={3} th5_alive={4} cancel_called={5} step5_done={6}",
                    sw.ElapsedMilliseconds, outcome, childPid, IsPidAlive(childPid), th5.IsAlive, cancelCalled, File.Exists(step5Done)));
                Assert(outcome == LauncherForm.Step5WakeOutcome.PublishFailed
                    && firstErr is IOException && firstErr.Message.IndexOf(blockedFlag, StringComparison.OrdinalIgnoreCase) >= 0
                    && canceled && cancelCalled
                    && childPid > 0 && !IsPidAlive(childPid)
                    && !th5.IsAlive && !File.Exists(step5Done)
                    && sw.ElapsedMilliseconds < 10000,
                    "r50_50d_waiting_video_still_fails_and_reaps_on_dir_collision",
                    "wall=" + sw.ElapsedMilliseconds + "ms pid=" + childPid);
            }

            // --- R50-E1 & R50-E2: Another CPU lane fails first (both while video is waiting AND while video is waiting on gate.WaitForAll) ---
            {
                string caseDir = Path.Combine(dir, "50e1_other_lane_fails_while_waiting");
                Directory.CreateDirectory(caseDir);
                string blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                Directory.CreateDirectory(blockedFlag);
                string step5Done = Path.Combine(caseDir, "step5.done");

                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                int publishCalls = 0;
                int childPid = 0;
                var signalState = new LauncherForm.Step5SignalState();
                var waitingEv = new ManualResetEventSlim(false);
                var cpuDone = new ManualResetEventSlim(false);

                Action killAll = delegate { LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren); };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                var sw = Stopwatch.StartNew();
                var th5 = new Thread(delegate() {
                    try {
                        string doubleArgs = string.Format(CultureInfo.InvariantCulture,
                            "--step5-worker-double --mode hybrid-wait --flag \"{0}\" --workers 2", blockedFlag);
                        int rc = RunTrackedChildDouble(selfExe, doubleArgs, caseDir, procLock, activeJobs, activeChildren,
                            delegate { return canceled; }, killAll, out childPid, waitingEv, signalState);
                        if (rc != 0) throw new InvalidOperationException("rc=" + rc);
                        if (!signalState.TryMarkToolSucceeded(delegate { return canceled; })) throw new OperationCanceledException();
                        LauncherForm.TryFinalizeStep5CheckpointStatic(signalState, delegate { return canceled; },
                            delegate { lock (errLock) { return firstErr; } },
                            delegate { File.WriteAllText(step5Done, "v3:s5:must-not-write", new UTF8Encoding(false)); });
                    } catch (Exception ex) {
                        signalState.MarkFailedOrCanceled();
                        recErr(ex);
                    }
                });
                var thCpu = new Thread(delegate() {
                    try {
                        waitingEv.Wait(5000);
                        throw new InvalidOperationException("OTHER_LANE_FIRST_ERROR");
                    } catch (Exception ex) {
                        recErr(ex);
                    }
                });

                th5.Start();
                thCpu.Start();
                LauncherForm.Step5WakeOutcome outcome = LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, blockedFlag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    null,
                    signalState,
                    delegate(string p) {
                        Interlocked.Increment(ref publishCalls);
                        LauncherForm.PublishSwStartFlagOrFail(p);
                    });
                sw.Stop();
                waitingEv.Dispose();
                cpuDone.Dispose();

                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [50E1 OTHER_LANE_FAIL_WAITING] wall={0}ms outcome={1} publish_calls={2} child_pid={3} alive={4} step5_done={5} first_err='{6}'",
                    sw.ElapsedMilliseconds, outcome, publishCalls, childPid, IsPidAlive(childPid), File.Exists(step5Done),
                    firstErr == null ? "none" : firstErr.Message));
                Assert(outcome == LauncherForm.Step5WakeOutcome.SkippedFailedOrCanceled
                    && publishCalls == 0
                    && firstErr != null && firstErr.Message == "OTHER_LANE_FIRST_ERROR"
                    && canceled && !IsPidAlive(childPid) && !th5.IsAlive && !File.Exists(step5Done),
                    "r50_50e1_other_lane_first_error_preserved_and_waiting_child_reaped",
                    "wall=" + sw.ElapsedMilliseconds + "ms");
            }

            {
                string caseDir = Path.Combine(dir, "50e2_other_lane_fails_while_waiting_gate");
                Directory.CreateDirectory(caseDir);
                string blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                Directory.CreateDirectory(blockedFlag);
                string step5Done = Path.Combine(caseDir, "step5.done");

                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                int publishCalls = 0;
                int childPid = 0;
                var gate = new VerifiedGate();
                var signalState = new LauncherForm.Step5SignalState();
                var toolMarkedEv = new ManualResetEventSlim(false);
                var cpuDone = new ManualResetEventSlim(false);

                Action killAll = delegate {
                    gate.PulseCancel();
                    LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren);
                };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    gate.MarkFailed(ex);
                    canceled = true;
                    killAll();
                };

                var sw = Stopwatch.StartNew();
                var th5 = new Thread(delegate() {
                    try {
                        int rc = RunTrackedChildDouble(selfExe, "--step5-worker-double --mode immediate-ok", caseDir,
                            procLock, activeJobs, activeChildren, delegate { return canceled; }, killAll, out childPid, null, signalState);
                        if (rc != 0) throw new InvalidOperationException("rc=" + rc);
                        if (!signalState.TryMarkToolSucceeded(delegate { return canceled; })) throw new OperationCanceledException();
                        toolMarkedEv.Set();
                        // Wait on VerifiedGate (Step 1 verification incomplete!)
                        gate.WaitForAll(delegate { return canceled; });
                        if (!LauncherForm.TryFinalizeStep5CheckpointStatic(signalState, delegate { return canceled; },
                            delegate { lock (errLock) { return firstErr; } },
                            delegate { File.WriteAllText(step5Done, "v3:s5:must-not-write", new UTF8Encoding(false)); })) {
                            throw new OperationCanceledException();
                        }
                    } catch (Exception ex) {
                        signalState.MarkFailedOrCanceled();
                        recErr(ex);
                    }
                });
                var thCpu = new Thread(delegate() {
                    try {
                        toolMarkedEv.Wait(5000);
                        throw new InvalidOperationException("STEP1_INPUT_VERIFY_FAILED");
                    } catch (Exception ex) {
                        recErr(ex);
                    }
                });

                th5.Start();
                thCpu.Start();
                LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, blockedFlag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    null,
                    signalState,
                    delegate(string p) {
                        Interlocked.Increment(ref publishCalls);
                        LauncherForm.PublishSwStartFlagOrFail(p);
                    });
                sw.Stop();
                toolMarkedEv.Dispose();
                cpuDone.Dispose();

                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [50E2 OTHER_LANE_FAIL_WAIT_GATE] wall={0}ms publish_calls={1} step5_done={2} first_err='{3}'",
                    sw.ElapsedMilliseconds, publishCalls, File.Exists(step5Done),
                    firstErr == null ? "none" : firstErr.Message));
                Assert(publishCalls == 0
                    && firstErr != null && firstErr.Message == "STEP1_INPUT_VERIFY_FAILED"
                    && !File.Exists(step5Done) && !th5.IsAlive,
                    "r50_50e2_input_verify_fail_blocks_step5_done_even_after_tool_ok",
                    "wall=" + sw.ElapsedMilliseconds + "ms");
            }

            // --- R50-F: Video itself fails (exit 7) before CPU finishes -> NEVER treated as success, firstErr preserved ---
            {
                string caseDir = Path.Combine(dir, "50f_video_failed_early");
                Directory.CreateDirectory(caseDir);
                string blockedFlag = Path.Combine(caseDir, "bink_sw_go.flag");
                Directory.CreateDirectory(blockedFlag);
                string step5Done = Path.Combine(caseDir, "step5.done");

                var procLock = new object();
                var activeJobs = new List<IntPtr>();
                var activeChildren = new List<Process>();
                var errLock = new object();
                Exception firstErr = null;
                bool canceled = false;
                int publishCalls = 0;
                int childPid = 0;
                var signalState = new LauncherForm.Step5SignalState();
                var th5FailedEv = new ManualResetEventSlim(false);
                var cpuDone = new ManualResetEventSlim(false);

                Action killAll = delegate { LauncherForm.TerminateTrackedChildrenStatic(procLock, activeJobs, activeChildren); };
                Action<Exception> recErr = delegate(Exception ex) {
                    if (ex == null || ex is OperationCanceledException) return;
                    lock (errLock) { if (firstErr == null) firstErr = ex; }
                    canceled = true;
                    killAll();
                };

                var sw = Stopwatch.StartNew();
                var th5 = new Thread(delegate() {
                    try {
                        int rc = RunTrackedChildDouble(selfExe, "--step5-worker-double --mode fail-fast", caseDir,
                            procLock, activeJobs, activeChildren, delegate { return canceled; }, killAll, out childPid, null, signalState);
                        if (rc != 0) throw new InvalidOperationException("BINK_FAIL_RC_" + rc);
                        if (!signalState.TryMarkToolSucceeded(delegate { return canceled; })) throw new OperationCanceledException();
                        LauncherForm.TryFinalizeStep5CheckpointStatic(signalState, delegate { return canceled; },
                            delegate { lock (errLock) { return firstErr; } },
                            delegate { File.WriteAllText(step5Done, "v3:s5:must-not-write", new UTF8Encoding(false)); });
                    } catch (Exception ex) {
                        signalState.MarkFailedOrCanceled();
                        recErr(ex);
                    } finally {
                        th5FailedEv.Set();
                    }
                });
                var thCpu = new Thread(delegate() {
                    th5FailedEv.Wait(5000);
                });

                th5.Start();
                thCpu.Start();
                LauncherForm.Step5WakeOutcome outcome = LauncherForm.CoordinateStep5AfterCpuHeavyStatic(
                    new List<Thread> { thCpu },
                    cpuDone,
                    th5,
                    LauncherForm.ResolveStep5SwStartFlag(2, blockedFlag),
                    delegate { return canceled; },
                    delegate { lock (errLock) { return firstErr; } },
                    recErr,
                    killAll,
                    null,
                    signalState,
                    delegate(string p) {
                        Interlocked.Increment(ref publishCalls);
                        LauncherForm.PublishSwStartFlagOrFail(p);
                    });
                sw.Stop();
                th5FailedEv.Dispose();
                cpuDone.Dispose();

                Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                    "  [50F VIDEO_FAILED_EARLY] wall={0}ms outcome={1} state={2} publish_calls={3} step5_done={4} first_err='{5}'",
                    sw.ElapsedMilliseconds, outcome, signalState.State, publishCalls, File.Exists(step5Done),
                    firstErr == null ? "none" : firstErr.Message));
                Assert(outcome == LauncherForm.Step5WakeOutcome.SkippedFailedOrCanceled
                    && signalState.State == LauncherForm.Step5WakeState.FailedOrCanceled
                    && publishCalls == 0
                    && firstErr != null && firstErr.Message == "BINK_FAIL_RC_7"
                    && !File.Exists(step5Done) && !th5.IsAlive,
                    "r50_50f_failed_video_never_treated_as_success_and_preserves_bink_error",
                    "wall=" + sw.ElapsedMilliseconds + "ms");
            }
        }

        private static void TestKbmPrefsAndRamStatus() {
            Console.WriteLine("=== [KBM & RAM] Prefs Parsing/Clamping + System RAM Advisory ===");
            double sens;
            bool inv;

            LauncherForm.ParseKbmPrefsStatic(null, out sens, out inv);
            Assert(Math.Abs(sens - 0.07) < 1e-6 && !inv, "kbm_prefs_default_when_null");

            LauncherForm.ParseKbmPrefsStatic("# comment\nsens=0.12\ninvert_y=1\n", out sens, out inv);
            Assert(Math.Abs(sens - 0.12) < 1e-6 && inv, "kbm_prefs_valid_parse");

            string formatted = LauncherForm.FormatKbmPrefsStatic(sens, inv);
            double sens2;
            bool inv2;
            LauncherForm.ParseKbmPrefsStatic(formatted, out sens2, out inv2);
            Assert(Math.Abs(sens2 - 0.12) < 1e-6 && inv2, "kbm_prefs_roundtrip");

            LauncherForm.ParseKbmPrefsStatic("sens=0.001\ninvert_y=true", out sens, out inv);
            Assert(Math.Abs(sens - 0.01) < 1e-6 && inv, "kbm_prefs_clamp_low");

            LauncherForm.ParseKbmPrefsStatic("sens=9.5\ninvert_y=0", out sens, out inv);
            Assert(Math.Abs(sens - 1.00) < 1e-6 && !inv, "kbm_prefs_clamp_high");

            LauncherForm.ParseKbmPrefsStatic("sens=abc\ninvert_y=0", out sens, out inv);
            Assert(Math.Abs(sens - 0.07) < 1e-6 && !inv, "kbm_prefs_invalid_fallback");

            var envMap = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            LauncherForm.ApplyKbmLaunchEnvStatic(delegate(string k, string v) { envMap[k] = v; }, 0.15, true);
            Assert(envMap.ContainsKey("GTA6_MOUSE_SENS") && envMap["GTA6_MOUSE_SENS"] == "0.15"
                && envMap.ContainsKey("GTA6_MOUSE_INVERT_Y") && envMap["GTA6_MOUSE_INVERT_Y"] == "1",
                "kbm_launch_env_applied");

            bool belowMin, tightWarn;
            string s8 = LauncherForm.FormatRamStatusStatic(8UL * 1024 * 1024 * 1024, 4UL * 1024 * 1024 * 1024, out belowMin, out tightWarn);
            Assert(belowMin && !tightWarn && s8.Contains("低于 16 GB"), "ram_status_8gb_below_min");

            string s16 = LauncherForm.FormatRamStatusStatic(16UL * 1024 * 1024 * 1024, 10UL * 1024 * 1024 * 1024, out belowMin, out tightWarn);
            Assert(!belowMin && tightWarn && s16.Contains("最低要求"), "ram_status_16gb_tight");

            string s32 = LauncherForm.FormatRamStatusStatic(32UL * 1024 * 1024 * 1024, 22UL * 1024 * 1024 * 1024, out belowMin, out tightWarn);
            Assert(!belowMin && !tightWarn && s32.Contains("满足推荐要求"), "ram_status_32gb_ok");

            bool gpuWarn;
            string gAmd8 = LauncherForm.FormatGpuAdvisoryNoteStatic(false, 8192, out gpuWarn);
            Assert(gpuWarn && gAmd8.Contains("低于最低配置") && gAmd8.Contains("1080p") && !gAmd8.Contains("N 卡"), "gpu_advisory_amd_8gb_warn");

            string gAmd10 = LauncherForm.FormatGpuAdvisoryNoteStatic(false, 10240, out gpuWarn);
            Assert(gpuWarn && gAmd10.Contains("低于最低配置"), "gpu_advisory_amd_10gb_warn");

            string gAmd12 = LauncherForm.FormatGpuAdvisoryNoteStatic(false, 12288, out gpuWarn);
            Assert(!gpuWarn && string.IsNullOrEmpty(gAmd12), "gpu_advisory_amd_12gb_ok");

            string gAmd16 = LauncherForm.FormatGpuAdvisoryNoteStatic(false, 16384, out gpuWarn);
            Assert(!gpuWarn && string.IsNullOrEmpty(gAmd16), "gpu_advisory_amd_16gb_ok");

            string gNv12 = LauncherForm.FormatGpuAdvisoryNoteStatic(true, 12288, out gpuWarn);
            Assert(gpuWarn && gNv12.Contains("Wave32") && gNv12.Contains("待验证") && !gNv12.Contains("低于最低配置"), "gpu_advisory_nv_12gb_wave32_note");

            string gNv8 = LauncherForm.FormatGpuAdvisoryNoteStatic(true, 8192, out gpuWarn);
            Assert(gpuWarn && gNv8.Contains("Wave32") && gNv8.Contains("低于最低配置") && gNv8.Contains("1080p"), "gpu_advisory_nv_8gb_both_warnings");
        }

        private static void TestDisplayModeAndUnifiedPrefs() {
            Console.WriteLine("=== [DISPLAY & PREFS] Resolution Parsing/Env + Unified launcher_prefs.txt ===");
            string canon, err;
            int w, h;

            Assert(LauncherForm.TryParseDisplayModeStatic(null, out canon, out w, out h, out err) && canon == "auto" && w == 0 && h == 0, "disp_null_auto");
            Assert(LauncherForm.TryParseDisplayModeStatic("", out canon, out w, out h, out err) && canon == "auto", "disp_empty_auto");
            Assert(LauncherForm.TryParseDisplayModeStatic("AUTO", out canon, out w, out h, out err) && canon == "auto", "disp_auto_ci");
            Assert(LauncherForm.TryParseDisplayModeStatic("desktop", out canon, out w, out h, out err) && canon == "auto", "disp_desktop_auto");
            Assert(LauncherForm.TryParseDisplayModeStatic("跟随桌面（自动）", out canon, out w, out h, out err) && canon == "auto", "disp_cn_auto");
            Assert(LauncherForm.TryParseDisplayModeStatic("720p", out canon, out w, out h, out err) && canon == "1280x720" && w == 1280 && h == 720, "disp_720p");
            Assert(LauncherForm.TryParseDisplayModeStatic("900p", out canon, out w, out h, out err) && canon == "1600x900" && w == 1600 && h == 900, "disp_900p");
            Assert(LauncherForm.TryParseDisplayModeStatic("1080p", out canon, out w, out h, out err) && canon == "1920x1080" && w == 1920 && h == 1080, "disp_1080p");
            Assert(LauncherForm.TryParseDisplayModeStatic("1440p", out canon, out w, out h, out err) && canon == "2560x1440" && w == 2560 && h == 1440, "disp_1440p");
            Assert(LauncherForm.TryParseDisplayModeStatic("4k", out canon, out w, out h, out err) && canon == "3840x2160" && w == 3840 && h == 2160, "disp_4k");
            Assert(LauncherForm.TryParseDisplayModeStatic("2160p", out canon, out w, out h, out err) && canon == "3840x2160" && w == 3840 && h == 2160, "disp_2160p");
            Assert(LauncherForm.TryParseDisplayModeStatic("2560\u00D71440", out canon, out w, out h, out err) && canon == "2560x1440", "disp_unicode_times");
            Assert(LauncherForm.TryParseDisplayModeStatic(" 1600 * 900 ", out canon, out w, out h, out err) && canon == "1600x900", "disp_star_spaces");
            Assert(LauncherForm.TryParseDisplayModeStatic("640x360", out canon, out w, out h, out err) && canon == "640x360", "disp_min_bound");
            Assert(LauncherForm.TryParseDisplayModeStatic("7680x4320", out canon, out w, out h, out err) && canon == "7680x4320", "disp_max_bound");

            // Invalid cases rejected
            Assert(!LauncherForm.TryParseDisplayModeStatic("320x240", out canon, out w, out h, out err) && !string.IsNullOrEmpty(err), "disp_reject_below_min");
            Assert(!LauncherForm.TryParseDisplayModeStatic("640x358", out canon, out w, out h, out err), "disp_reject_h_below_min");
            Assert(!LauncherForm.TryParseDisplayModeStatic("7682x4320", out canon, out w, out h, out err), "disp_reject_above_max");
            Assert(!LauncherForm.TryParseDisplayModeStatic("1921x1080", out canon, out w, out h, out err), "disp_reject_odd_w");
            Assert(!LauncherForm.TryParseDisplayModeStatic("1920x1081", out canon, out w, out h, out err), "disp_reject_odd_h");
            Assert(!LauncherForm.TryParseDisplayModeStatic("-1920x1080", out canon, out w, out h, out err), "disp_reject_negative");
            Assert(!LauncherForm.TryParseDisplayModeStatic("notares", out canon, out w, out h, out err), "disp_reject_garbage");
            Assert(!LauncherForm.TryParseDisplayModeStatic("1920", out canon, out w, out h, out err), "disp_reject_single_num");

            Assert(LauncherForm.NormalizeDisplayModeOrFallbackStatic("4k", "auto") == "3840x2160", "disp_norm_valid");
            Assert(LauncherForm.NormalizeDisplayModeOrFallbackStatic("1921x1080", "1920x1080") == "1920x1080", "disp_norm_fallback");
            Assert(LauncherForm.NormalizeDisplayModeOrFallbackStatic("bad", "also_bad") == "auto", "disp_norm_default_auto");

            string hintAuto = LauncherForm.FormatDisplayModeHintStatic("auto", 2560, 1440);
            Assert(hintAuto.Contains("2560\u00D71440") && hintAuto.Contains("无边框全屏"), "disp_hint_auto");
            string hintWin = LauncherForm.FormatDisplayModeHintStatic("1920x1080", 2560, 1440);
            Assert(hintWin.Contains("窗口模式") && hintWin.Contains("1920\u00D71080"), "disp_hint_windowed");
            string hintEq = LauncherForm.FormatDisplayModeHintStatic("2560x1440", 2560, 1440);
            Assert(hintEq.Contains("无边框全屏") && hintEq.Contains("= 桌面"), "disp_hint_equal_desktop");
            string hint4k = LauncherForm.FormatDisplayModeHintStatic("3840x2160", 2560, 1440);
            Assert(hint4k.Contains("无边框全屏") && hint4k.Contains("3840\u00D72160"), "disp_hint_above_desktop_4k");

            var envMap = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            LauncherForm.ApplyDisplayLaunchEnvStatic(delegate(string k, string v) { envMap[k] = v; }, "auto");
            Assert(envMap["GTA6_DISPLAY_MODE"] == "auto", "disp_env_auto");
            LauncherForm.ApplyDisplayLaunchEnvStatic(delegate(string k, string v) { envMap[k] = v; }, "1920x1080");
            Assert(envMap["GTA6_DISPLAY_MODE"] == "1920x1080", "disp_env_1080p");
            LauncherForm.ApplyDisplayLaunchEnvStatic(delegate(string k, string v) { envMap[k] = v; }, "4k");
            Assert(envMap["GTA6_DISPLAY_MODE"] == "3840x2160", "disp_env_4k_canonical");
            LauncherForm.ApplyDisplayLaunchEnvStatic(delegate(string k, string v) { envMap[k] = v; }, "1921x1080");
            Assert(envMap["GTA6_DISPLAY_MODE"] == "auto", "disp_env_invalid_fallback_auto");

            // Unified launcher_prefs.txt parsing & roundtrip
            var pDef = LauncherForm.ParseLauncherPrefsStatic(null);
            Assert(Math.Abs(pDef.MouseSens - 0.07) < 1e-6 && !pDef.InvertY && pDef.DisplayMode == "auto" && pDef.AutoUpdate && pDef.UpdateFeed == "",
                "prefs_defaults");

            var pCustom = new LauncherForm.LauncherPrefsData {
                MouseSens = 0.14,
                InvertY = true,
                DisplayMode = "1920x1080",
                AutoUpdate = false,
                UpdateFeed = "https://github.com/Native-Game-S/doomsday/releases/latest/download/latest.json"
            };
            string prefsTxt = LauncherForm.FormatLauncherPrefsStatic(pCustom);
            var pRt = LauncherForm.ParseLauncherPrefsStatic(prefsTxt);
            Assert(Math.Abs(pRt.MouseSens - 0.14) < 1e-6 && pRt.InvertY && pRt.DisplayMode == "1920x1080" && !pRt.AutoUpdate && pRt.UpdateFeed == pCustom.UpdateFeed,
                "prefs_roundtrip");

            var pCorrupt = LauncherForm.ParseLauncherPrefsStatic("display_mode=1921x999\nauto_update=off\nupdate_feed=file:///C:/evil\n");
            Assert(pCorrupt.DisplayMode == "auto" && !pCorrupt.AutoUpdate && pCorrupt.UpdateFeed == "",
                "prefs_corrupt_display_fallback_and_safe_feed");

            // Legacy %LocalAppData%\{doomsdy,GTA6NativePC} -> %LocalAppData%\doomsday one-time migration (launcher_prefs + kbm_prefs + last_source/output)
            {
                string migWork = Path.Combine(Path.GetTempPath(), "doomsday_mig_test_" + Guid.NewGuid().ToString("N"));
                try {
                    // Case 1: Only legacy GTA6NativePC\launcher_prefs.txt exists
                    string localApp1 = Path.Combine(migWork, "la1");
                    string root1 = Path.Combine(migWork, "root1");
                    string build1 = Path.Combine(migWork, "build1");
                    Directory.CreateDirectory(Path.Combine(localApp1, "GTA6NativePC"));
                    Directory.CreateDirectory(root1);
                    Directory.CreateDirectory(build1);
                    string legPrefsPath = Path.Combine(localApp1, "GTA6NativePC", "launcher_prefs.txt");
                    string legPrefsContent = "sens=0.23\ninvert_y=1\ndisplay_mode=1920x1080\nauto_update=0\n";
                    File.WriteAllText(legPrefsPath, legPrefsContent, new UTF8Encoding(false));

                    bool mig1;
                    var pMig1 = LauncherForm.LoadLauncherPrefsWithMigrationStatic(root1, build1, localApp1, out mig1, null);
                    string newPrefsPath = Path.Combine(localApp1, "doomsday", "launcher_prefs.txt");
                    Assert(mig1 && Math.Abs(pMig1.MouseSens - 0.23) < 1e-6 && pMig1.InvertY
                        && pMig1.DisplayMode == "1920x1080" && !pMig1.AutoUpdate && pMig1.UpdateFeed == ""
                        && File.Exists(newPrefsPath) && File.ReadAllText(legPrefsPath, Encoding.UTF8) == legPrefsContent,
                        "prefs_migrate_legacy_gta6nativepc_once");

                    // Second load reads from doomsday without migrating again
                    bool mig1b;
                    var pMig1b = LauncherForm.LoadLauncherPrefsWithMigrationStatic(root1, build1, localApp1, out mig1b, null);
                    Assert(!mig1b && Math.Abs(pMig1b.MouseSens - 0.23) < 1e-6 && pMig1b.DisplayMode == "1920x1080" && !pMig1b.AutoUpdate,
                        "prefs_migrate_second_load_uses_new_dir_without_remigrating");

                    // Case 2: Only legacy kbm_prefs.txt exists in GTA6NativePC
                    string localApp2 = Path.Combine(migWork, "la2");
                    string root2 = Path.Combine(migWork, "root2");
                    string build2 = Path.Combine(migWork, "build2");
                    Directory.CreateDirectory(Path.Combine(localApp2, "GTA6NativePC"));
                    Directory.CreateDirectory(root2);
                    Directory.CreateDirectory(build2);
                    File.WriteAllText(Path.Combine(localApp2, "GTA6NativePC", "kbm_prefs.txt"), "sens=0.19\ninvert_y=1\n", new UTF8Encoding(false));
                    bool mig2;
                    var pMig2 = LauncherForm.LoadLauncherPrefsWithMigrationStatic(root2, build2, localApp2, out mig2, null);
                    Assert(mig2 && Math.Abs(pMig2.MouseSens - 0.19) < 1e-6 && pMig2.InvertY
                        && File.Exists(Path.Combine(localApp2, "doomsday", "launcher_prefs.txt")),
                        "prefs_migrate_legacy_gta6nativepc_kbm_prefs_compat");

                    // Case 3: Root launcher_prefs.txt takes priority over legacy dirs
                    string localApp3 = Path.Combine(migWork, "la3");
                    string root3 = Path.Combine(migWork, "root3");
                    Directory.CreateDirectory(Path.Combine(localApp3, "doomsdy"));
                    Directory.CreateDirectory(Path.Combine(localApp3, "GTA6NativePC"));
                    Directory.CreateDirectory(root3);
                    File.WriteAllText(Path.Combine(localApp3, "doomsdy", "launcher_prefs.txt"), "sens=0.41\ndisplay_mode=1600x900\n", new UTF8Encoding(false));
                    File.WriteAllText(Path.Combine(localApp3, "GTA6NativePC", "launcher_prefs.txt"), "sens=0.33\ndisplay_mode=1280x720\n", new UTF8Encoding(false));
                    File.WriteAllText(Path.Combine(root3, "launcher_prefs.txt"), "sens=0.09\ndisplay_mode=2560x1440\n", new UTF8Encoding(false));
                    bool mig3;
                    var pMig3 = LauncherForm.LoadLauncherPrefsWithMigrationStatic(root3, "", localApp3, out mig3, null);
                    Assert(!mig3 && Math.Abs(pMig3.MouseSens - 0.09) < 1e-6 && pMig3.DisplayMode == "2560x1440",
                        "prefs_root_dir_takes_precedence_over_legacy");

                    // Case 4: Legacy doomsdy\launcher_prefs.txt -> doomsday & takes priority over GTA6NativePC
                    string localApp4 = Path.Combine(migWork, "la4");
                    string root4 = Path.Combine(migWork, "root4");
                    Directory.CreateDirectory(Path.Combine(localApp4, "doomsdy"));
                    Directory.CreateDirectory(Path.Combine(localApp4, "GTA6NativePC"));
                    Directory.CreateDirectory(root4);
                    string doomsdyPrefsPath = Path.Combine(localApp4, "doomsdy", "launcher_prefs.txt");
                    string doomsdyPrefsTxt = "sens=0.27\ninvert_y=1\ndisplay_mode=1600x900\nauto_update=1\n";
                    File.WriteAllText(doomsdyPrefsPath, doomsdyPrefsTxt, new UTF8Encoding(false));
                    File.WriteAllText(Path.Combine(localApp4, "GTA6NativePC", "launcher_prefs.txt"), "sens=0.11\ndisplay_mode=1280x720\n", new UTF8Encoding(false));
                    bool mig4;
                    var pMig4 = LauncherForm.LoadLauncherPrefsWithMigrationStatic(root4, "", localApp4, out mig4, null);
                    string newPrefs4 = Path.Combine(localApp4, "doomsday", "launcher_prefs.txt");
                    Assert(mig4 && Math.Abs(pMig4.MouseSens - 0.27) < 1e-6 && pMig4.InvertY
                        && pMig4.DisplayMode == "1600x900" && pMig4.AutoUpdate && pMig4.UpdateFeed == ""
                        && File.Exists(newPrefs4) && File.ReadAllText(doomsdyPrefsPath, Encoding.UTF8) == doomsdyPrefsTxt,
                        "prefs_migrate_doomsdy_over_gta6nativepc");

                    // Case 5: Legacy doomsdy\kbm_prefs.txt -> doomsday\launcher_prefs.txt
                    string localApp5 = Path.Combine(migWork, "la5");
                    string root5 = Path.Combine(migWork, "root5");
                    Directory.CreateDirectory(Path.Combine(localApp5, "doomsdy"));
                    Directory.CreateDirectory(root5);
                    File.WriteAllText(Path.Combine(localApp5, "doomsdy", "kbm_prefs.txt"), "sens=0.17\ninvert_y=1\n", new UTF8Encoding(false));
                    bool mig5;
                    var pMig5 = LauncherForm.LoadLauncherPrefsWithMigrationStatic(root5, "", localApp5, out mig5, null);
                    Assert(mig5 && Math.Abs(pMig5.MouseSens - 0.17) < 1e-6 && pMig5.InvertY
                        && File.Exists(Path.Combine(localApp5, "doomsday", "launcher_prefs.txt")),
                        "prefs_migrate_doomsdy_kbm_prefs_compat");

                    // Case 6: Legacy last_output.txt migrates once (GTA6NativePC fallback & doomsdy priority)
                    File.WriteAllText(Path.Combine(localApp1, "GTA6NativePC", "last_output.txt"), @"E:\doomsday", new UTF8Encoding(false));
                    string outMigrated = LauncherForm.ReadUserConfigWithLegacyMigrationStatic(localApp1, "last_output.txt", null);
                    Assert(outMigrated == @"E:\doomsday" && File.Exists(Path.Combine(localApp1, "doomsday", "last_output.txt")),
                        "prefs_migrate_legacy_gta6nativepc_last_output");

                    File.WriteAllText(Path.Combine(localApp4, "doomsdy", "last_output.txt"), @"F:\doomsday_from_doomsdy", new UTF8Encoding(false));
                    File.WriteAllText(Path.Combine(localApp4, "GTA6NativePC", "last_output.txt"), @"G:\old_gta6", new UTF8Encoding(false));
                    string outMigrated4 = LauncherForm.ReadUserConfigWithLegacyMigrationStatic(localApp4, "last_output.txt", null);
                    Assert(outMigrated4 == @"F:\doomsday_from_doomsdy" && File.Exists(Path.Combine(localApp4, "doomsday", "last_output.txt")),
                        "prefs_migrate_doomsdy_last_output_priority");
                } finally {
                    try { if (Directory.Exists(migWork)) Directory.Delete(migWork, true); } catch { }
                }
            }
        }

        private static readonly string[] SyntheticRequiredFiles = new string[] {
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

        private static void PopulateSyntheticPackageDir(string dir, string version, int seq, string payloadTag) {
            if (Directory.Exists(dir)) Directory.Delete(dir, true);
            Directory.CreateDirectory(dir);
            foreach (string rel in SyntheticRequiredFiles) {
                string full = Path.Combine(dir, rel.Replace('/', Path.DirectorySeparatorChar));
                Directory.CreateDirectory(Path.GetDirectoryName(full));
                string content = (rel == "version.txt") ? (version + "\n") : (payloadTag + ":" + rel + ":" + version);
                File.WriteAllText(full, content, new UTF8Encoding(false));
            }
            if (seq > 0) {
                string meta = string.Format(CultureInfo.InvariantCulture, "seq={0}\nversion={1}\ncommit_ts=1766000000\n", seq, version);
                File.WriteAllText(Path.Combine(dir, "scripts", "build_meta.txt"), meta, new UTF8Encoding(false));
            }
        }

        private static void BuildZipFromDir(string srcDir, string zipPath, Dictionary<string, string> extraEntries) {
            if (File.Exists(zipPath)) File.Delete(zipPath);
            string srcFull = Path.GetFullPath(srcDir).TrimEnd('\\', '/');
            using (var fs = new FileStream(zipPath, FileMode.Create, FileAccess.ReadWrite))
            using (var arch = new ZipArchive(fs, ZipArchiveMode.Create, false, Encoding.UTF8)) {
                if (Directory.Exists(srcFull)) {
                    foreach (string f in Directory.GetFiles(srcFull, "*", SearchOption.AllDirectories)) {
                        string rel = f.Substring(srcFull.Length + 1).Replace('\\', '/');
                        var e = arch.CreateEntry(rel, CompressionLevel.Fastest);
                        using (var es = e.Open())
                        using (var rf = File.OpenRead(f)) {
                            rf.CopyTo(es);
                        }
                    }
                }
                if (extraEntries != null) {
                    foreach (var kv in extraEntries) {
                        var e = arch.CreateEntry(kv.Key, CompressionLevel.Fastest);
                        byte[] b = Encoding.UTF8.GetBytes(kv.Value ?? "");
                        using (var es = e.Open()) {
                            es.Write(b, 0, b.Length);
                        }
                    }
                }
            }
        }

        private sealed class LoopbackHttpTestServer : IDisposable {
            private readonly TcpListener _listener;
            private readonly Thread _thread;
            private volatile bool _stopped;
            private readonly Dictionary<string, Func<byte[]>> _routes;
            public int Port { get; private set; }

            public LoopbackHttpTestServer(Dictionary<string, Func<byte[]>> routes) {
                _routes = routes;
                _listener = new TcpListener(IPAddress.Loopback, 0);
                _listener.Start();
                Port = ((IPEndPoint)_listener.LocalEndpoint).Port;
                _thread = new Thread(ServeLoop);
                _thread.IsBackground = true;
                _thread.Start();
            }

            private void ServeLoop() {
                while (!_stopped) {
                    TcpClient client = null;
                    try {
                        client = _listener.AcceptTcpClient();
                    } catch {
                        break;
                    }
                    TcpClient c = client;
                    ThreadPool.QueueUserWorkItem(delegate { HandleClient(c); });
                }
            }

            private void HandleClient(TcpClient client) {
                using (client) {
                    try {
                        client.ReceiveTimeout = 5000;
                        client.SendTimeout = 5000;
                        using (var ns = client.GetStream())
                        using (var sr = new StreamReader(ns, Encoding.ASCII, false, 1024, true)) {
                            string reqLine = sr.ReadLine();
                            if (string.IsNullOrEmpty(reqLine)) return;
                            string line;
                            while (!string.IsNullOrEmpty(line = sr.ReadLine())) { }
                            string[] parts = reqLine.Split(' ');
                            string rawPath = parts.Length >= 2 ? parts[1] : "/";
                            int q = rawPath.IndexOf('?');
                            string path = q >= 0 ? rawPath.Substring(0, q) : rawPath;
                            Func<byte[]> handler;
                            byte[] rawResp;
                            if (_routes.TryGetValue(path, out handler)) {
                                rawResp = handler();
                            } else {
                                rawResp = MakeResponse("404 Not Found", "text/plain", Encoding.UTF8.GetBytes("not found"));
                            }
                            if (rawResp != null && rawResp.Length > 0) {
                                ns.Write(rawResp, 0, rawResp.Length);
                                ns.Flush();
                            }
                        }
                    } catch { }
                }
            }

            public static byte[] MakeResponse(string status, string contentType, byte[] body, long? overrideContentLength = null) {
                long cl = overrideContentLength.HasValue ? overrideContentLength.Value : (body != null ? body.Length : 0);
                string hdr = string.Format(CultureInfo.InvariantCulture,
                    "HTTP/1.1 {0}\r\nContent-Type: {1}\r\nContent-Length: {2}\r\nConnection: close\r\n\r\n",
                    status, contentType, cl);
                byte[] hb = Encoding.ASCII.GetBytes(hdr);
                if (body == null || body.Length == 0) return hb;
                byte[] all = new byte[hb.Length + body.Length];
                Buffer.BlockCopy(hb, 0, all, 0, hb.Length);
                Buffer.BlockCopy(body, 0, all, hb.Length, body.Length);
                return all;
            }

            public void Dispose() {
                _stopped = true;
                try { _listener.Stop(); } catch { }
            }
        }

        private static void TestAutoUpdateCoreAndSecurity(string workDir) {
            Console.WriteLine("=== [AUTO-UPDATE] Manifest, Compare, HTTP/SHA256, Zip-Slip, 2-Phase Apply & Rollback ===");
            string updWork = Path.Combine(workDir, "autoupdate_tests");
            if (Directory.Exists(updWork)) Directory.Delete(updWork, true);
            Directory.CreateDirectory(updWork);

            string dummySha = "F76B314C0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF81A5FF20";
            string validJson = "\uFEFF{\n"
                + "  \"schema\": 1,\n"
                + "  \"channel\": \"main\",\n"
                + "  \"seq\": 660,\n"
                + "  \"version\": \"abc1234\",\n"
                + "  \"commit_ts\": 1766390000,\n"
                + "  \"published\": \"2026-12-22T09:00:00Z\",\n"
                + "  \"filename\": \"doomsday-abc1234.zip\",\n"
                + "  \"url\": \"https://github.com/Native-Game-S/doomsday/releases/download/doomsday-abc1234/doomsday-abc1234.zip\",\n"
                + "  \"sha256\": \"" + dummySha.ToLowerInvariant() + "\",\n"
                + "  \"size\": 11106685,\n"
                + "  \"notes\": \"分辨率选择 + 自动更新\",\n"
                + "  \"future_ext\": [1, true, null, {\"nested\": \"ignored\"}]\n"
                + "}";

            LauncherForm.UpdateManifest m;
            string err;
            Assert(LauncherForm.TryParseUpdateManifestJsonStatic(validJson, out m, out err)
                && m != null && m.Seq == 660 && m.Version == "abc1234" && m.Sha256 == dummySha
                && m.Size == 11106685 && m.Channel == "main" && m.Notes.Contains("自动更新"),
                "upd_manifest_valid_with_bom_and_unknown_fields", err);

            Assert(!LauncherForm.TryParseUpdateManifestJsonStatic("{broken", out m, out err), "upd_manifest_reject_malformed_json");
            Assert(!LauncherForm.TryParseUpdateManifestJsonStatic("{\"seq\":660,\"url\":\"https://x/a.zip\",\"sha256\":\"" + dummySha + "\",\"size\":10}", out m, out err),
                "upd_manifest_reject_missing_version");
            Assert(!LauncherForm.TryParseUpdateManifestJsonStatic("{\"version\":\"abc\",\"seq\":0,\"url\":\"https://x/a.zip\",\"sha256\":\"" + dummySha + "\",\"size\":10}", out m, out err),
                "upd_manifest_reject_zero_seq");
            Assert(!LauncherForm.TryParseUpdateManifestJsonStatic("{\"version\":\"abc\",\"seq\":10,\"url\":\"ftp://x/a.zip\",\"sha256\":\"" + dummySha + "\",\"size\":10}", out m, out err),
                "upd_manifest_reject_non_http_url");
            Assert(!LauncherForm.TryParseUpdateManifestJsonStatic("{\"version\":\"abc\",\"seq\":10,\"url\":\"https://x/a.zip\",\"sha256\":\"short\",\"size\":10}", out m, out err),
                "upd_manifest_reject_bad_sha256");
            Assert(!LauncherForm.TryParseUpdateManifestJsonStatic("{\"version\":\"abc\",\"seq\":10,\"url\":\"https://x/a.zip\",\"sha256\":\"" + dummySha + "\",\"size\":0}", out m, out err),
                "upd_manifest_reject_zero_size");
            Assert(!LauncherForm.TryParseUpdateManifestJsonStatic("{\"version\":\"abc\",\"seq\":10,\"url\":\"https://x/a.zip\",\"sha256\":\"" + dummySha + "\",\"size\":10,\"published\":\"not-a-date\"}", out m, out err),
                "upd_manifest_reject_bad_published_iso");

            // ReadLocalBuildSeqStatic
            string metaDir = Path.Combine(updWork, "meta_test");
            PopulateSyntheticPackageDir(metaDir, "33ea277", 654, "old");
            Assert(LauncherForm.ReadLocalBuildSeqStatic(metaDir, "33ea277") == 654, "upd_read_local_seq_match");
            Assert(LauncherForm.ReadLocalBuildSeqStatic(metaDir, "other99") == 0, "upd_read_local_seq_mismatch_ignored");
            Assert(LauncherForm.ReadLocalBuildSeqStatic(Path.Combine(updWork, "nonexistent"), "33ea277") == 0, "upd_read_local_seq_missing");

            // Feed URL resolution priority
            Assert(LauncherForm.ResolveUpdateFeedUrlStatic("http://cli", "http://env", "http://pref") == "http://cli", "upd_feed_prio_cli");
            Assert(LauncherForm.ResolveUpdateFeedUrlStatic("", "http://env", "http://pref") == "http://env", "upd_feed_prio_env");
            Assert(LauncherForm.ResolveUpdateFeedUrlStatic("", "", "http://pref") == "http://pref", "upd_feed_prio_pref");
            Assert(LauncherForm.ResolveUpdateFeedUrlStatic("", "", "") == LauncherForm.DefaultUpdateFeedUrl
                && LauncherForm.DefaultUpdateFeedUrl == "https://github.com/Native-Game-S/doomsday/releases/latest/download/latest.json",
                "upd_feed_prio_default_github_releases");

            // Version comparison rules
            var remote660 = new LauncherForm.UpdateManifest { Version = "abc1234", Seq = 660 };
            string cmpReason;
            Assert(LauncherForm.CompareUpdateVersionStatic("33ea277", 654, remote660, out cmpReason) == LauncherForm.UpdateCompareResult.UpdateAvailable,
                "upd_cmp_newer_seq_available", cmpReason);
            Assert(LauncherForm.CompareUpdateVersionStatic("abc1234", 660, remote660, out cmpReason) == LauncherForm.UpdateCompareResult.UpToDate,
                "upd_cmp_same_hash_uptodate", cmpReason);
            Assert(LauncherForm.CompareUpdateVersionStatic("other99", 660, remote660, out cmpReason) == LauncherForm.UpdateCompareResult.UpToDate,
                "upd_cmp_same_seq_uptodate", cmpReason);
            Assert(LauncherForm.CompareUpdateVersionStatic("newer99", 661, remote660, out cmpReason) == LauncherForm.UpdateCompareResult.OlderThanLocal,
                "upd_cmp_older_remote_no_downgrade", cmpReason);
            Assert(LauncherForm.CompareUpdateVersionStatic("33ea277", 0, remote660, out cmpReason) == LauncherForm.UpdateCompareResult.UpdateAvailable,
                "upd_cmp_legacy_no_seq_upgrades", cmpReason);
            Assert(LauncherForm.CompareUpdateVersionStatic("dev", 0, remote660, out cmpReason) == LauncherForm.UpdateCompareResult.DevSkip,
                "upd_cmp_dev_build_skips", cmpReason);
            Assert(LauncherForm.CompareUpdateVersionStatic("33ea277", 654, null, out cmpReason) == LauncherForm.UpdateCompareResult.Invalid,
                "upd_cmp_null_invalid", cmpReason);

            // Pure numeric semantic version (0.0.1+) & legacy hash (bf4b935 seq=695) -> 0.0.1 transition
            var remoteSemver001 = new LauncherForm.UpdateManifest { Version = "0.0.1", Seq = 720 };
            var remoteSemver002 = new LauncherForm.UpdateManifest { Version = "0.0.2", Seq = 725 };
            Assert(LauncherForm.CompareUpdateVersionStatic("bf4b935", 695, remoteSemver001, out cmpReason) == LauncherForm.UpdateCompareResult.UpdateAvailable,
                "upd_cmp_legacy_bf4b935_to_semver_001", cmpReason);
            Assert(LauncherForm.CompareUpdateVersionStatic("0.0.1", 720, remoteSemver001, out cmpReason) == LauncherForm.UpdateCompareResult.UpToDate,
                "upd_cmp_semver_001_same_uptodate", cmpReason);
            Assert(LauncherForm.CompareUpdateVersionStatic("0.0.1", 720, remoteSemver002, out cmpReason) == LauncherForm.UpdateCompareResult.UpdateAvailable,
                "upd_cmp_semver_001_to_002_available", cmpReason);
            Assert(LauncherForm.CompareUpdateVersionStatic("0.0.2", 725, remoteSemver001, out cmpReason) == LauncherForm.UpdateCompareResult.OlderThanLocal,
                "upd_cmp_semver_002_no_downgrade_to_001", cmpReason);
            Assert(LauncherForm.CompareUpdateVersionStatic("0.0.1", 0, remoteSemver002, out cmpReason) == LauncherForm.UpdateCompareResult.UpdateAvailable,
                "upd_cmp_semver_fallback_no_seq_upgrades", cmpReason);
            Assert(LauncherForm.CompareUpdateVersionStatic("0.0.2", 0, remoteSemver001, out cmpReason) == LauncherForm.UpdateCompareResult.OlderThanLocal,
                "upd_cmp_semver_fallback_no_seq_no_downgrade", cmpReason);
            string semMetaDir = Path.Combine(updWork, "meta_semver_test");
            Directory.CreateDirectory(Path.Combine(semMetaDir, "scripts"));
            File.WriteAllText(Path.Combine(semMetaDir, "scripts", "build_meta.txt"),
                "seq=720\nversion=0.0.1\ncommit_rev=6ba3549\ncommit_ts=1798000000\n", new UTF8Encoding(false));
            Assert(LauncherForm.ReadLocalBuildSeqStatic(semMetaDir, "0.0.1") == 720, "upd_read_local_seq_semver_with_commit_rev");

            // Prepare valid & tampered ZIPs for HTTP + extraction tests
            string newPkgSrc = Path.Combine(updWork, "new_pkg_src");
            PopulateSyntheticPackageDir(newPkgSrc, "new9999", 999, "NEW_PAYLOAD");
            string goodZipPath = Path.Combine(updWork, "good.zip");
            BuildZipFromDir(newPkgSrc, goodZipPath, null);
            byte[] goodZipBytes = File.ReadAllBytes(goodZipPath);
            string goodZipSha = Sha256File(goodZipPath);

            byte[] tamperedZipBytes = (byte[])goodZipBytes.Clone();
            tamperedZipBytes[tamperedZipBytes.Length / 2] ^= 0xFF;

            // Loopback HTTP tests (200 OK, 404, malformed JSON, timeout, unreachable, SHA-256 verify & tamper reject)
            var routes = new Dictionary<string, Func<byte[]>>(StringComparer.OrdinalIgnoreCase);
            routes["/latest.json"] = delegate {
                return LoopbackHttpTestServer.MakeResponse("200 OK", "application/json", Encoding.UTF8.GetBytes(validJson));
            };
            routes["/bad.json"] = delegate {
                return LoopbackHttpTestServer.MakeResponse("200 OK", "application/json", Encoding.UTF8.GetBytes("{not_json"));
            };
            routes["/slow.json"] = delegate {
                Thread.Sleep(3500);
                return LoopbackHttpTestServer.MakeResponse("200 OK", "application/json", Encoding.UTF8.GetBytes(validJson));
            };
            routes["/good.zip"] = delegate {
                return LoopbackHttpTestServer.MakeResponse("200 OK", "application/zip", goodZipBytes);
            };
            routes["/tampered.zip"] = delegate {
                return LoopbackHttpTestServer.MakeResponse("200 OK", "application/zip", tamperedZipBytes);
            };
            routes["/trunc.zip"] = delegate {
                byte[] half = new byte[Math.Max(1, goodZipBytes.Length / 2)];
                Buffer.BlockCopy(goodZipBytes, 0, half, 0, half.Length);
                return LoopbackHttpTestServer.MakeResponse("200 OK", "application/zip", half, goodZipBytes.Length);
            };

            using (var srv = new LoopbackHttpTestServer(routes)) {
                string baseUrl = "http://127.0.0.1:" + srv.Port.ToString(CultureInfo.InvariantCulture);
                string body;
                Assert(LauncherForm.FetchManifestJsonStatic(baseUrl + "/latest.json", 2000, 5000, out body, out err)
                    && LauncherForm.TryParseUpdateManifestJsonStatic(body, out m, out err),
                    "upd_http_fetch_valid_manifest", err);
                Assert(!LauncherForm.FetchManifestJsonStatic(baseUrl + "/missing404.json", 2000, 5000, out body, out err)
                    && err != null && err.Contains("404"),
                    "upd_http_fetch_404_handled", err);
                Assert(LauncherForm.FetchManifestJsonStatic(baseUrl + "/bad.json", 2000, 5000, out body, out err)
                    && !LauncherForm.TryParseUpdateManifestJsonStatic(body, out m, out err),
                    "upd_http_fetch_bad_json_rejected", err);

                var swTo = Stopwatch.StartNew();
                bool slowOk = LauncherForm.FetchManifestJsonStatic(baseUrl + "/slow.json", 1000, 1200, out body, out err);
                swTo.Stop();
                Assert(!slowOk && swTo.ElapsedMilliseconds < 3200,
                    "upd_http_fetch_timeout_aborts_cleanly", "ms=" + swTo.ElapsedMilliseconds + " err=" + err);

                string partGood = Path.Combine(updWork, "dl_good.part");
                Assert(LauncherForm.DownloadAndVerifyPackageStatic(baseUrl + "/good.zip", partGood, goodZipBytes.Length, goodZipSha, 2000, 5000, null, null, null, out err)
                    && File.Exists(partGood) && Sha256File(partGood) == goodZipSha,
                    "upd_http_download_sha256_ok", err);

                string partTamper = Path.Combine(updWork, "dl_tamper.part");
                Assert(!LauncherForm.DownloadAndVerifyPackageStatic(baseUrl + "/tampered.zip", partTamper, goodZipBytes.Length, goodZipSha, 2000, 5000, null, null, null, out err)
                    && err != null && err.Contains("SHA-256") && !File.Exists(partTamper),
                    "upd_http_download_tampered_rejected_and_part_deleted", err);

                string partTrunc = Path.Combine(updWork, "dl_trunc.part");
                Assert(!LauncherForm.DownloadAndVerifyPackageStatic(baseUrl + "/trunc.zip", partTrunc, goodZipBytes.Length, goodZipSha, 2000, 5000, null, null, null, out err)
                    && !File.Exists(partTrunc),
                    "upd_http_download_truncated_rejected_and_part_deleted", err);
            }

            // Closed port / offline test
            {
                string body;
                var tmpL = new TcpListener(IPAddress.Loopback, 0);
                tmpL.Start();
                int deadPort = ((IPEndPoint)tmpL.LocalEndpoint).Port;
                tmpL.Stop();
                Assert(!LauncherForm.FetchManifestJsonStatic("http://127.0.0.1:" + deadPort + "/latest.json", 1000, 2000, out body, out err),
                    "upd_http_offline_closed_port_fails_cleanly", err);
            }

            // Zip-slip, forbidden extensions, allowlist & package shape checks
            {
                string normRel;
                Assert(!LauncherForm.IsSafeUpdateRelativePathStatic("../evil.txt", out normRel, out err), "upd_zipslip_dotdot");
                Assert(!LauncherForm.IsSafeUpdateRelativePathStatic("tools/../../evil.txt", out normRel, out err), "upd_zipslip_nested_dotdot");
                Assert(!LauncherForm.IsSafeUpdateRelativePathStatic("/etc/evil", out normRel, out err), "upd_zipslip_leading_slash");
                Assert(!LauncherForm.IsSafeUpdateRelativePathStatic("C:\\Windows\\evil.dll", out normRel, out err), "upd_zipslip_drive_letter");
                Assert(LauncherForm.IsSafeUpdateRelativePathStatic("tools/pe_relinker.exe", out normRel, out err) && normRel == "tools/pe_relinker.exe", "upd_zipslip_valid_rel");

                string slipZip = Path.Combine(updWork, "slip.zip");
                BuildZipFromDir(newPkgSrc, slipZip, new Dictionary<string, string> { { "../escaped_evil.txt", "pwn" } });
                string slipStage = Path.Combine(updWork, "stage_slip");
                Assert(!LauncherForm.ExtractAndValidatePackageStatic(slipZip, slipStage, "new9999", out err)
                    && !Directory.Exists(slipStage) && !File.Exists(Path.Combine(updWork, "escaped_evil.txt")),
                    "upd_extract_rejects_zipslip", err);

                string rpfZip = Path.Combine(updWork, "forbid_rpf.zip");
                BuildZipFromDir(newPkgSrc, rpfZip, new Dictionary<string, string> { { "assets/shaders.rpf", "fake_rpf" } });
                string rpfStage = Path.Combine(updWork, "stage_rpf");
                Assert(!LauncherForm.ExtractAndValidatePackageStatic(rpfZip, rpfStage, "new9999", out err) && !Directory.Exists(rpfStage),
                    "upd_extract_rejects_forbidden_rpf", err);

                string extraRootZip = Path.Combine(updWork, "extra_root.zip");
                BuildZipFromDir(newPkgSrc, extraRootZip, new Dictionary<string, string> { { "rogue.exe", "bad" } });
                string extraStage = Path.Combine(updWork, "stage_extra");
                Assert(!LauncherForm.ExtractAndValidatePackageStatic(extraRootZip, extraStage, "new9999", out err) && !Directory.Exists(extraStage),
                    "upd_extract_rejects_unlisted_root_file", err);

                string missingDir = Path.Combine(updWork, "missing_src");
                PopulateSyntheticPackageDir(missingDir, "new9999", 999, "MISS");
                File.Delete(Path.Combine(missingDir, "tools", "pe_relinker.exe"));
                string missingZip = Path.Combine(updWork, "missing.zip");
                BuildZipFromDir(missingDir, missingZip, null);
                string missStage = Path.Combine(updWork, "stage_miss");
                Assert(!LauncherForm.ExtractAndValidatePackageStatic(missingZip, missStage, "new9999", out err) && !Directory.Exists(missStage),
                    "upd_extract_rejects_missing_required_file", err);

                string wrongVerStage = Path.Combine(updWork, "stage_wrongver");
                Assert(!LauncherForm.ExtractAndValidatePackageStatic(goodZipPath, wrongVerStage, "other88", out err) && !Directory.Exists(wrongVerStage),
                    "upd_extract_rejects_version_mismatch", err);

                Assert(LauncherForm.IsAllowedPackageMemberStatic("doomsday启动器.exe"), "upd_allowlist_accepts_doomsday_launcher");
                Assert(!LauncherForm.IsAllowedPackageMemberStatic("GTA6启动器.exe"), "upd_allowlist_rejects_legacy_gta6_launcher");
                Assert(!LauncherForm.IsAllowedPackageMemberStatic("doomsdy启动器.exe"), "upd_allowlist_rejects_legacy_doomsdy_launcher");
                Assert(!LauncherForm.IsAllowedPackageMemberStatic("assets/levels.rpf"), "upd_allowlist_rejects_rpf_ext");
                Assert(!LauncherForm.IsAllowedPackageMemberStatic("assets/foo.ttpf"), "upd_allowlist_rejects_ttpf_ext");
                Assert(!LauncherForm.IsAllowedPackageMemberStatic("assets/foo.bin"), "upd_allowlist_rejects_bin_ext");
                Assert(LauncherForm.IsAllowedPackageMemberStatic("tools/THIRD_PARTY_NOTICES.txt"), "upd_allowlist_accepts_tools_notices");
                Assert(LauncherForm.IsAllowedPackageMemberStatic("d3d12/D3D12Core.dll"), "upd_allowlist_accepts_agility_d3d12core");
                Assert(LauncherForm.IsAllowedPackageMemberStatic("d3d12/LICENSE.txt"), "upd_allowlist_accepts_agility_license");
                Assert(!LauncherForm.IsAllowedPackageMemberStatic("d3d12/bad.bin"), "upd_allowlist_rejects_d3d12_bin_ext");
                Assert(!LauncherForm.IsAllowedPackageMemberStatic("d3d12/bad.rpf"), "upd_allowlist_rejects_d3d12_rpf_ext");

                string missingAgilityDir = Path.Combine(updWork, "src_missing_agility");
                PopulateSyntheticPackageDir(missingAgilityDir, "new9999", 999, "NEW_PAYLOAD");
                File.Delete(Path.Combine(missingAgilityDir, "d3d12", "D3D12Core.dll"));
                string missingAgilityZip = Path.Combine(updWork, "missing_agility.zip");
                BuildZipFromDir(missingAgilityDir, missingAgilityZip, null);
                string missAgilityStage = Path.Combine(updWork, "stage_miss_agility");
                Assert(!LauncherForm.ExtractAndValidatePackageStatic(missingAgilityZip, missAgilityStage, "new9999", out err)
                    && !Directory.Exists(missAgilityStage) && err != null && err.Contains("d3d12/D3D12Core.dll"),
                    "upd_extract_rejects_missing_agility_d3d12core", err);

                string legacyLauncherZip = Path.Combine(updWork, "legacy_launcher.zip");
                BuildZipFromDir(newPkgSrc, legacyLauncherZip, new Dictionary<string, string> { { "GTA6启动器.exe", "old_name_rejected" } });
                string legacyStage = Path.Combine(updWork, "stage_legacy_launcher");
                Assert(!LauncherForm.ExtractAndValidatePackageStatic(legacyLauncherZip, legacyStage, "new9999", out err) && !Directory.Exists(legacyStage),
                    "upd_extract_rejects_legacy_gta6_launcher_exe", err);

                string legacyDoomsdyZip = Path.Combine(updWork, "legacy_doomsdy_launcher.zip");
                BuildZipFromDir(newPkgSrc, legacyDoomsdyZip, new Dictionary<string, string> { { "doomsdy启动器.exe", "typo_name_rejected" } });
                string legacyDoomsdyStage = Path.Combine(updWork, "stage_legacy_doomsdy_launcher");
                Assert(!LauncherForm.ExtractAndValidatePackageStatic(legacyDoomsdyZip, legacyDoomsdyStage, "new9999", out err) && !Directory.Exists(legacyDoomsdyStage),
                    "upd_extract_rejects_legacy_doomsdy_launcher_exe", err);

                string okStage = Path.Combine(updWork, "stage_ok");
                Assert(LauncherForm.ExtractAndValidatePackageStatic(goodZipPath, okStage, "new9999", out err) && Directory.Exists(okStage),
                    "upd_extract_valid_package_ok", err);
            }

            // 2-phase apply: busy guard + mid-replace fault rollback + clean replace preserving user prefs & output sentinel
            {
                string liveRoot = Path.Combine(updWork, "live_root");
                PopulateSyntheticPackageDir(liveRoot, "33ea277", 654, "OLD_PAYLOAD");
                string prefsPath = Path.Combine(liveRoot, "launcher_prefs.txt");
                File.WriteAllText(prefsPath, "sens=0.11\ninvert_y=1\ndisplay_mode=1920x1080\nauto_update=1\n", new UTF8Encoding(false));
                string prefsOrigSha = Sha256File(prefsPath);

                string fakeOutputSentinel = Path.Combine(updWork, "fake_290gb_output", "assets", "levels.rpf");
                Directory.CreateDirectory(Path.GetDirectoryName(fakeOutputSentinel));
                File.WriteAllText(fakeOutputSentinel, "DO_NOT_TOUCH_290GB_RPF_SENTINEL", new UTF8Encoding(false));
                string sentinelOrigSha = Sha256File(fakeOutputSentinel);

                var origHashes = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                foreach (string rel in SyntheticRequiredFiles) {
                    origHashes[rel] = Sha256File(Path.Combine(liveRoot, rel.Replace('/', Path.DirectorySeparatorChar)));
                }

                // A. Busy guard blocks apply without modifying anything
                string stageBusy = Path.Combine(updWork, "stage_busy");
                Assert(LauncherForm.ExtractAndValidatePackageStatic(goodZipPath, stageBusy, "new9999", out err), "upd_prep_stage_busy");
                string bakDir;
                Assert(!LauncherForm.ApplyStagedUpdateStatic(liveRoot, stageBusy, "33ea277", "new9999", true, null, out bakDir, out err, null)
                    && bakDir == null && File.ReadAllText(Path.Combine(liveRoot, "version.txt")).Trim() == "33ea277",
                    "upd_apply_blocked_when_busy", err);

                // B. Mid-replace fault right after doomsday启动器.exe -> automatic full rollback restores every original file
                string stageFault = Path.Combine(updWork, "stage_fault");
                Assert(LauncherForm.ExtractAndValidatePackageStatic(goodZipPath, stageFault, "new9999", out err), "upd_prep_stage_fault");
                bool faultOk = LauncherForm.ApplyStagedUpdateStatic(
                    liveRoot, stageFault, "33ea277", "new9999", false, null, out bakDir, out err,
                    delegate(string rel) {
                        if (string.Equals(rel, "doomsday启动器.exe", StringComparison.OrdinalIgnoreCase)) {
                            throw new IOException("simulated disk fault after launcher exe");
                        }
                    });
                bool allRestored = !faultOk && Sha256File(prefsPath) == prefsOrigSha && Sha256File(fakeOutputSentinel) == sentinelOrigSha;
                foreach (var kv in origHashes) {
                    string p = Path.Combine(liveRoot, kv.Key.Replace('/', Path.DirectorySeparatorChar));
                    if (!File.Exists(p) || Sha256File(p) != kv.Value) allRestored = false;
                }
                Assert(allRestored, "upd_apply_fault_triggers_full_rollback", err);

                // C. Clean 2-phase apply replaces all package files, creates backup, removes staging, preserves prefs & output sentinel
                string stageClean = Path.Combine(updWork, "stage_clean");
                Assert(LauncherForm.ExtractAndValidatePackageStatic(goodZipPath, stageClean, "new9999", out err), "upd_prep_stage_clean");
                bool applyOk = LauncherForm.ApplyStagedUpdateStatic(liveRoot, stageClean, "33ea277", "new9999", false, null, out bakDir, out err, null);
                bool allUpdated = applyOk && !string.IsNullOrEmpty(bakDir) && Directory.Exists(bakDir)
                    && !Directory.Exists(stageClean)
                    && File.ReadAllText(Path.Combine(liveRoot, "version.txt")).Trim() == "new9999"
                    && LauncherForm.ReadLocalBuildSeqStatic(liveRoot, "new9999") == 999
                    && Sha256File(Path.Combine(bakDir, "version.txt")) == origHashes["version.txt"]
                    && Sha256File(prefsPath) == prefsOrigSha
                    && Sha256File(fakeOutputSentinel) == sentinelOrigSha;
                foreach (string rel in SyntheticRequiredFiles) {
                    string liveF = Path.Combine(liveRoot, rel.Replace('/', Path.DirectorySeparatorChar));
                    string expF = Path.Combine(newPkgSrc, rel.Replace('/', Path.DirectorySeparatorChar));
                    if (!File.Exists(liveF) || Sha256File(liveF) != Sha256File(expF)) allUpdated = false;
                }
                Assert(allUpdated, "upd_apply_clean_replace_preserves_prefs_and_output_sentinel", "bak=" + bakDir);
            }
        }

        private static void TestDirectionHUiAndAnimations(string workDir) {
            Console.WriteLine("=== [DIRECTION H UI] WPF Single-EXE Layout, Controls, States, Branding & Animation Pause ===");

            // 1. Exhaustive ambient animation pause truth table
            Assert(LauncherForm.ShouldRunAmbientAnimationStatic(true, false, false, true), "ui_h_anim_runs_when_active_normal_idle");
            Assert(!LauncherForm.ShouldRunAmbientAnimationStatic(false, false, false, true), "ui_h_anim_pauses_when_inactive");
            Assert(!LauncherForm.ShouldRunAmbientAnimationStatic(true, true, false, true), "ui_h_anim_pauses_when_minimized");
            Assert(!LauncherForm.ShouldRunAmbientAnimationStatic(true, false, true, true), "ui_h_anim_pauses_when_game_running");
            Assert(!LauncherForm.ShouldRunAmbientAnimationStatic(true, false, false, false), "ui_h_anim_pauses_when_os_disables_anim");

            // 2. Live WPF LauncherForm offscreen verification on an STA thread with isolated GTA6_TEST_LOCALAPPDATA
            string isoLocalApp = Path.Combine(workDir, "ui_h_localappdata");
            Directory.CreateDirectory(isoLocalApp);
            string prevLocalApp = Environment.GetEnvironmentVariable("GTA6_TEST_LOCALAPPDATA");
            Exception staErr = null;

            var sta = new Thread(delegate() {
                try {
                    Environment.SetEnvironmentVariable("GTA6_TEST_LOCALAPPDATA", isoLocalApp);
                    var form = new LauncherForm(null, null, false, false, true, ProcessPriorityClass.Normal, null, false, null, null);
                    try {
                        // Fixed 960x580 borderless geometry
                        Assert(Math.Abs(form.Width - 960.0) < 0.1 && Math.Abs(form.Height - 580.0) < 0.1
                            && form.ResizeMode == System.Windows.ResizeMode.NoResize
                            && form.WindowStyle == System.Windows.WindowStyle.None,
                            "ui_h_fixed_960x580_borderless_window");

                        // Branding & zero legacy/forbidden leak in visible UI tree
                        string allText = form.CollectAllUiVisibleTextForAudit();
                        Assert(form.Title.StartsWith("doomsday — 安装与启动器 (", StringComparison.Ordinal),
                            "ui_h_window_title_lowercase_doomsday", form.Title);
                        Assert(allText.IndexOf("GTA VI", StringComparison.OrdinalIgnoreCase) < 0
                            && allText.IndexOf("GTA6", StringComparison.OrdinalIgnoreCase) < 0
                            && allText.IndexOf("Rockstar", StringComparison.OrdinalIgnoreCase) < 0
                            && allText.IndexOf("doomsdy", StringComparison.OrdinalIgnoreCase) < 0,
                            "ui_h_zero_forbidden_brand_strings");

                        // Ready state & tab transitions keep fixed 960x580
                        form.InjectDemoUiStateForVerification("ready");
                        Assert(form.CurrentTab == LauncherTab.Home && !form.HasActiveError && !form.IsInlineLogVisible
                            && form.ConvertButtonText == "开始转译" && form.PlayButtonText == "开始游戏",
                            "ui_h_state_ready");

                        form.SwitchTab(LauncherTab.Config, false);
                        Assert(form.CurrentTab == LauncherTab.Config && Math.Abs(form.Height - 580.0) < 0.1,
                            "ui_h_switch_to_config_fixed_height");

                        // Config controls: 7 display modes, custom resolution validation & apply, KBM & auto-update
                        Assert(form.DisplayModeComboCount == 7, "ui_h_display_combo_has_7_items");
                        form.SelectDisplayModeIndexForTest(6); // "自定义…"
                        Assert(form.IsCustomResInputVisible, "ui_h_custom_res_input_visible_on_select");
                        form.ApplyCustomResTextForTest("1921x1080");
                        Assert(form.GetDisplayModeStateForTest() == "auto" && form.DisplayHintText.Contains("自定义分辨率无效"),
                            "ui_h_custom_res_rejects_odd_width");
                        form.ApplyCustomResTextForTest("2048x1152");
                        Assert(form.GetDisplayModeStateForTest() == "2048x1152" && !form.DisplayHintText.Contains("无效"),
                            "ui_h_custom_res_applies_valid_even");

                        form.SetMouseSensTextForTest("0.18");
                        form.SetInvertYForTest(true);
                        form.SetAutoUpdateForTest(false);
                        Assert(Math.Abs(form.MouseSensValue - 0.18) < 1e-6 && form.MouseInvertYValue && !form.AutoUpdateValue,
                            "ui_h_kbm_and_autoupdate_controls_update_state");

                        string savedPrefs = Path.Combine(isoLocalApp, "doomsday", "launcher_prefs.txt");
                        Assert(File.Exists(savedPrefs) && File.ReadAllText(savedPrefs, Encoding.UTF8).Contains("display_mode=2048x1152")
                            && File.ReadAllText(savedPrefs, Encoding.UTF8).Contains("sens=0.18")
                            && File.ReadAllText(savedPrefs, Encoding.UTF8).Contains("invert_y=1")
                            && File.ReadAllText(savedPrefs, Encoding.UTF8).Contains("auto_update=0"),
                            "ui_h_controls_persist_to_isolated_launcher_prefs");

                        // Help modal open & close
                        form.SetHelpModalVisible(true, false);
                        Assert(form.IsHelpModalOpen, "ui_h_help_modal_opens");
                        form.SetHelpModalVisible(false, false);
                        Assert(!form.IsHelpModalOpen, "ui_h_help_modal_closes");

                        // Converting state (62.4% + inline 3-line log + eclipse arc)
                        form.InjectDemoUiStateForVerification("converting");
                        Assert(form.CurrentTab == LauncherTab.Home && form.IsInlineLogVisible
                            && Math.Abs(form.CurrentProgressPermille - 624.0) < 0.1
                            && form.ConvertButtonText.Contains("62.4%"),
                            "ui_h_state_converting_62_4_pct");

                        // Complete state (▶ 开始游戏 enabled + staged update pill)
                        form.InjectDemoUiStateForVerification("complete");
                        Assert(form.PlayButtonText == "▶ 开始游戏" && form.IsApplyUpdateVisible && form.IsTopUpdatePillVisible
                            && Math.Abs(form.CurrentProgressPermille - 1000.0) < 0.1,
                            "ui_h_state_complete_and_update_pill");

                        // Log view
                        form.InjectDemoUiStateForVerification("log");
                        Assert(form.CurrentTab == LauncherTab.Log && form.LogText.Contains("levels.rpf") && Math.Abs(form.Height - 580.0) < 0.1,
                            "ui_h_state_log_view_populated");

                        // Alert state
                        form.InjectDemoUiStateForVerification("alert");
                        Assert(form.CurrentTab == LauncherTab.Config && form.HasActiveError
                            && form.CurrentErrorText.Contains("重叠") && form.GpuInfoText.Contains("D3D12 增强屏障"),
                            "ui_h_state_alert_banner_and_hw_warnings");

                        // Live ambient storyboard begin / pause / resume lifecycle
                        form.SetWindowActiveForTest(true);
                        Assert(form.IsAmbientAnimationRunning, "ui_h_storyboard_starts_when_active");
                        form.SetWindowActiveForTest(false);
                        Assert(!form.IsAmbientAnimationRunning, "ui_h_storyboard_pauses_on_deactivate");
                        form.SetWindowActiveForTest(true);
                        Assert(form.IsAmbientAnimationRunning, "ui_h_storyboard_resumes_on_activate");
                        form.SetGameRunningState(true);
                        Assert(!form.IsAmbientAnimationRunning && form.IsGameRunningState, "ui_h_storyboard_pauses_on_game_run");
                        form.SetGameRunningState(false);
                        Assert(form.IsAmbientAnimationRunning && !form.IsGameRunningState, "ui_h_storyboard_resumes_on_game_exit");
                    } finally {
                        form.Close();
                    }
                } catch (Exception ex) {
                    staErr = ex;
                } finally {
                    Environment.SetEnvironmentVariable("GTA6_TEST_LOCALAPPDATA", prevLocalApp);
                }
            });
            sta.SetApartmentState(ApartmentState.STA);
            sta.Start();
            sta.Join();
            Assert(staErr == null, "ui_h_sta_suite_completed_without_exception", staErr == null ? "" : staErr.ToString());
        }

        public static int Main(string[] args) {
            Console.OutputEncoding = Encoding.UTF8;
            if (args != null && args.Length > 0 && args[0] == "--step5-worker-double") {
                return RunStep5WorkerDouble(args);
            }

            string workDir = null;
            for (int i = 0; i < args.Length; i++) {
                if (args[i] == "--work-dir" && i + 1 < args.Length) workDir = args[++i];
            }
            if (string.IsNullOrEmpty(workDir)) {
                workDir = Path.Combine(Path.GetTempPath(), "doomsday_launcher_tests_" + Guid.NewGuid().ToString("N"));
            }
            Directory.CreateDirectory(workDir);

            TestIssue2Step5Coordination(workDir);
            TestR50Step5EarlySuccessAndInterleaving(workDir);
            TestCoreLauncherGuardrails(workDir);
            TestKbmPrefsAndRamStatus();
            TestDisplayModeAndUnifiedPrefs();
            TestAutoUpdateCoreAndSecurity(workDir);
            TestDirectionHUiAndAnimations(workDir);

            Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                "LAUNCHER_REGRESSION_SUMMARY passed={0} failed={1}", _passed, _failed));
            return _failed == 0 ? 0 : 1;
        }
    }
}
