using System.Runtime.InteropServices;

namespace Pane.Services.Setup;

// 安装器内部文件边界；拒绝链接，避免递归操作越过目标目录。
internal static class SetupFiles
{
    public static string Full(string path) => Path.GetFullPath(path).TrimEnd(Path.DirectorySeparatorChar);
    public static void Check(string path)
    {
        if (IsLink(path)) throw new IOException($"对象本身是链接：{path}"); // 不翻译：内部异常
    }
    static bool IsLink(string path)
    {
        try { if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) == 0) return false; }
        catch (FileNotFoundException) { return false; }
        catch (DirectoryNotFoundException) { return false; }
        // 查对象自身的 tag，不打开目标或读取云文件内容；云占位符不属于名称代理。
        nint handle = FindFirstFileW(Path.TrimEndingDirectorySeparator(Path.GetFullPath(path)), out var data);
        if (handle == -1)
        {
            int error = Marshal.GetLastWin32Error();
            if (error is 2 or 3) return false;
            throw new IOException($"无法读取重解析标记：{path}", new System.ComponentModel.Win32Exception(error));
        }
        try { return (data.Attributes & FileAttributes.ReparsePoint) != 0 && IsNameSurrogate(data.ReparseTag); }
        finally { FindClose(handle); }
    }
    internal static bool IsNameSurrogate(uint tag) => (tag & 0x20000000u) != 0;

    // WIN32_FIND_DATAW 共 592 字节；只读取属性和 dwReserved0，保留其余字段空间。
    [StructLayout(LayoutKind.Explicit, Size = 592)]
    struct FindData
    {
        [FieldOffset(0)] public FileAttributes Attributes;
        [FieldOffset(36)] public uint ReparseTag;
    }
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    static extern nint FindFirstFileW(string path, out FindData data);
    [DllImport("kernel32.dll", ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool FindClose(nint handle);
    public static void Copy(string source, string destination)
    {
        ValidateTree(source); Check(destination);
        if (Directory.Exists(destination)) ValidateTree(destination);
        CopyTree(source, destination);
    }
    static void CopyTree(string source, string destination)
    {
        Directory.CreateDirectory(destination);
        foreach (string file in Directory.GetFiles(source))
        { Check(file); File.Copy(file, Path.Combine(destination, Path.GetFileName(file))); }
        foreach (string directory in Directory.GetDirectories(source))
            CopyTree(directory, Path.Combine(destination, Path.GetFileName(directory)));
    }
    public static void Delete(string path)
    {
        Check(path);
        if (!Directory.Exists(path)) return;
        // 先验证整棵树，再删除，避免部分删除后才发现链接。
        ValidateTree(path);
        Directory.Delete(path, true);
    }
    static void ValidateTree(string path)
    {
        Check(path);
        foreach (string item in Directory.EnumerateFileSystemEntries(path))
        {
            if (IsLink(item)) throw new IOException($"树里有链接：{item}（目录：{path}）"); // 不翻译：内部异常
            if (Directory.Exists(item)) ValidateTree(item);
        }
    }
    public static long Size(string path)
    {
        if (!Directory.Exists(path)) return 0;
        long size = 0;
        foreach (string item in Directory.EnumerateFileSystemEntries(path))
        {
            if (IsLink(item)) continue;
            size += Directory.Exists(item) ? Size(item) : new FileInfo(item).Length;
        }
        return size;
    }
    public static string? VersionOf(string exe)
    {
        if (!File.Exists(exe)) return null;
        var value = System.Diagnostics.FileVersionInfo.GetVersionInfo(exe).FileVersion;
        return Version.TryParse(value, out var version) ? $"{version.Major}.{version.Minor}.{version.Build}" : null;
    }
    public static int CompareVersions(string first, string second) => Parse(first).CompareTo(Parse(second));
    static Version Parse(string text)
    {
        var version = Version.Parse(text.Split('+')[0]);
        return new(version.Major, version.Minor, Math.Max(0, version.Build), Math.Max(0, version.Revision));
    }
}
