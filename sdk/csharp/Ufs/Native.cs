using System.Reflection;
using System.Runtime.InteropServices;

namespace Ufs;

/// <summary>Raw C ABI of the UFS core (see core/crates/ufs-ffi/include/ufs.h).</summary>
internal static class Native
{
    internal const string Lib = "ufs";

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    internal delegate void Callback(IntPtr userData, IntPtr json);

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern IntPtr ufs_version();

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern IntPtr ufs_init(byte[]? configJson, Callback? onEvent, IntPtr userData);

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern IntPtr ufs_last_error();

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern IntPtr ufs_call(IntPtr handle, byte[] requestJson);

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern void ufs_call_async(IntPtr handle, byte[] requestJson, Callback onDone, IntPtr userData);

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern void ufs_free(IntPtr s);

    [DllImport(Lib, CallingConvention = CallingConvention.Cdecl)]
    internal static extern void ufs_shutdown(IntPtr handle);

    static Native()
    {
        // UFS_LIB may point to the library file (ufs.dll / libufs.so / libufs.dylib).
        NativeLibrary.SetDllImportResolver(typeof(Native).Assembly, Resolve);
    }

    private static IntPtr Resolve(string name, Assembly assembly, DllImportSearchPath? path)
    {
        if (name != Lib) return IntPtr.Zero;
        var custom = Environment.GetEnvironmentVariable("UFS_LIB");
        if (!string.IsNullOrEmpty(custom) && NativeLibrary.TryLoad(custom, out var h)) return h;
        return NativeLibrary.TryLoad(name, assembly, path, out var d) ? d : IntPtr.Zero;
    }

    internal static byte[] Utf8Z(string s)
    {
        var n = System.Text.Encoding.UTF8.GetByteCount(s);
        var b = new byte[n + 1];
        System.Text.Encoding.UTF8.GetBytes(s, 0, s.Length, b, 0);
        return b;
    }

    /// <summary>Copies a UTF-8 string owned by UFS; frees it when <paramref name="free"/> is set.</summary>
    internal static string? Take(IntPtr p, bool free)
    {
        if (p == IntPtr.Zero) return null;
        try { return Marshal.PtrToStringUTF8(p); }
        finally { if (free) ufs_free(p); }
    }
}
