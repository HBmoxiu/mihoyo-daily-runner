using System.Runtime.InteropServices;

namespace MihoyoDailyRunner.UI.Services;

public static class Win32FileDialog
{
    private const int OFN_HIDEREADONLY = 0x00000004;
    private const int OFN_NOCHANGEDIR = 0x00000008;
    private const int OFN_PATHMUSTEXIST = 0x00000800;
    private const int OFN_FILEMUSTEXIST = 0x00001000;
    private const int OFN_EXPLORER = 0x00080000;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct OPENFILENAME
    {
        public int lStructSize;
        public IntPtr hwndOwner;
        public IntPtr hInstance;
        public IntPtr lpstrFilter;
        public IntPtr lpstrCustomFilter;
        public int nMaxCustFilter;
        public int nFilterIndex;
        public IntPtr lpstrFile;
        public int nMaxFile;
        public IntPtr lpstrFileTitle;
        public int nMaxFileTitle;
        public string? lpstrInitialDir;
        public string? lpstrTitle;
        public int Flags;
        public short nFileOffset;
        public short nFileExtension;
        public string? lpstrDefExt;
        public IntPtr lCustData;
        public IntPtr lpfnHook;
        public string? lpTemplateName;
        public IntPtr pvReserved;
        public int dwReserved;
        public int FlagsEx;
    }

    [DllImport("comdlg32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetOpenFileNameW(ref OPENFILENAME ofn);

    /// <summary>
    /// Opens a native Win32 file selection dialog that works reliably in both
    /// standard and elevated (Administrator UAC) unpackaged WinUI 3 apps.
    /// <paramref name="filter"/> must use '\0' separators and end with "\0\0".
    /// </summary>
    public static string? PickSingleFile(IntPtr ownerHwnd, string title, string filter)
    {
        var filterChars = filter.ToCharArray();
        var fileBuf = new char[4096];

        var filterHandle = GCHandle.Alloc(filterChars, GCHandleType.Pinned);
        var fileHandle = GCHandle.Alloc(fileBuf, GCHandleType.Pinned);
        try
        {
            var ofn = new OPENFILENAME
            {
                lStructSize = Marshal.SizeOf<OPENFILENAME>(),
                hwndOwner = ownerHwnd,
                lpstrFilter = filterHandle.AddrOfPinnedObject(),
                nFilterIndex = 1,
                lpstrFile = fileHandle.AddrOfPinnedObject(),
                nMaxFile = fileBuf.Length,
                lpstrTitle = title,
                Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY,
            };

            if (!GetOpenFileNameW(ref ofn))
            {
                return null;
            }

            var selected = Marshal.PtrToStringUni(fileHandle.AddrOfPinnedObject());
            return string.IsNullOrWhiteSpace(selected) ? null : selected;
        }
        finally
        {
            if (fileHandle.IsAllocated) fileHandle.Free();
            if (filterHandle.IsAllocated) filterHandle.Free();
        }
    }
}
