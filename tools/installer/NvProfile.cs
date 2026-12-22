using System;
using System.Runtime.InteropServices;

// NVAPI DRS v1, packed as in NVIDIA nvapi.h. Never modify a shared or global profile.
public static class NvProfile {
    [DllImport("nvapi64.dll", CallingConvention=CallingConvention.Cdecl)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    static extern IntPtr nvapi_QueryInterface(uint id);
    delegate int Init();
    delegate int Create(out IntPtr session);
    delegate int SessionOp(IntPtr session);
    delegate int Find(IntPtr session, [MarshalAs(UnmanagedType.LPWStr)] string name, out IntPtr profile);
    delegate int NewProfile(IntPtr session, ref Profile info, out IntPtr profile);
    delegate int AddApp(IntPtr session, IntPtr profile, ref Application app);
    delegate int Get(IntPtr session, IntPtr profile, uint id, ref Setting value);
    delegate int Set(IntPtr session, IntPtr profile, ref Setting value);

    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode, Pack=4)]
    struct Profile {
        public uint version;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst=2048)] public string name;
        public uint support, predefined, apps, settings;
    }
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode, Pack=4)]
    struct Application {
        public uint version, predefined;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst=2048)] public string file;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst=2048)] public string title;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst=2048)] public string launcher;
    }
    // DWORD member of each 4100-byte DRS value union.
    [StructLayout(LayoutKind.Explicit, Pack=4, Size=12320)]
    struct Setting {
        [FieldOffset(0)] public uint version;
        [FieldOffset(4100)] public uint id;
        [FieldOffset(4104)] public uint type;
        [FieldOffset(8220)] public uint value;
    }
    static T Api<T>(uint id) where T : class {
        var ptr = nvapi_QueryInterface(id);
        if (ptr == IntPtr.Zero) throw new InvalidOperationException("Missing NVAPI function " + id.ToString("X"));
        return (T)(object)Marshal.GetDelegateForFunctionPointer(ptr, typeof(T));
    }
    static void Check(string op, int status) {
        if (status != 0) throw new InvalidOperationException("NVAPI " + op + " status=" + status);
    }
    static uint Version<T>() { return 0x10000u | (uint)Marshal.SizeOf(typeof(T)); }
    public static void Apply(Action<string> log) {
        const string name = "doomsday";
        const uint id = 0x001ABC0F, requested = 0x80000000;
        int status = Api<Init>(0x0150e828)();
        if (status == -6) { log("NVAPI Initialize status=-6: no display device"); return; }
        Check("Initialize", status);
        IntPtr s, p;
        Check("CreateSession", Api<Create>(0x0694d52e)(out s));
        try {
            var load = Api<SessionOp>(0x375dbd6b);
            var find = Api<Find>(0x7e4a9a0b);
            var get = Api<Get>(0x73bf8338);
            loadSettings(load, s);
            status = find(s, name, out p);
            bool created = status == -163;
            if (created) {
                var profile = new Profile { version=Version<Profile>(), name=name };
                Check("CreateProfile", Api<NewProfile>(0xcc176068)(s, ref profile, out p));
                var app = new Application { version=Version<Application>(), file="doomsday.exe", title=name, launcher="" };
                Check("CreateApplication", Api<AddApp>(0x4347a9de)(s, p, ref app));
            } else Check("FindProfile", status);
            var v = new Setting { version=Version<Setting>(), id=id };
            status = get(s, p, id, ref v);
            if (status != -160) Check("GetSetting", status);
            log(String.Format("NVAPI doomsday.exe 0x{0:X8} requested=0x{1:X8} get_status={2} previous=0x{3:X8}", id, requested, status, v.value));
            if (created || status != 0 || v.value != requested) {
                v = new Setting { version=Version<Setting>(), id=id, value=requested };
                Check("SetSetting", Api<Set>(0x577dd202)(s, p, ref v));
                log("NVAPI SetSetting status=0");
                Check("SaveSettings", Api<SessionOp>(0xfcbc7e14)(s));
                log("NVAPI SaveSettings status=0");
                loadSettings(load, s);
                Check("ReloadProfile", find(s, name, out p));
                v = new Setting { version=Version<Setting>() };
                Check("ReadBack", get(s, p, id, ref v));
            } else log("NVAPI setting already applied; write skipped");
            log(String.Format("NVAPI ReadBack status=0 type={0} readback=0x{1:X8}", v.type, v.value));
            if (v.type != 0 || v.value != requested) throw new InvalidOperationException("DRS readback mismatch");
        } finally { Check("DestroySession", Api<SessionOp>(0xdad9cff8)(s)); }
    }
    static void loadSettings(SessionOp load, IntPtr session) { Check("LoadSettings", load(session)); }
}
