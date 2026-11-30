using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace FilesMate.Setup
{
    internal static class InstallFolderPicker
    {
        private const int Cancelled = unchecked((int)0x800704C7);
        private const uint FileSystemPath = 0x80058000;
        private const uint FolderOptions = 0x20 | 0x40 | 0x800 | 0x8 | 0x02000000;
        private static readonly Guid FileOpenDialog = new Guid("DC1C5A9C-E88A-4DDE-A5A1-60F82A20AEF7");

        public static string Choose(IWin32Window parent, string requestedPath)
        {
            string folder = ExistingFolder(requestedPath);
            try { return ChooseModern(parent.Handle, folder); }
            catch (COMException)
            {
                using (var dialog = new FolderBrowserDialog())
                {
                    dialog.Description = "选择 FilesMate 安装文件夹";
                    dialog.ShowNewFolderButton = true;
                    if (folder != null) dialog.SelectedPath = folder;
                    return dialog.ShowDialog(parent) == DialogResult.OK ? dialog.SelectedPath : null;
                }
            }
        }

        private static string ExistingFolder(string path)
        {
            try
            {
                if (String.IsNullOrWhiteSpace(path) || !Path.IsPathRooted(path.Trim())) return null;
                for (string folder = Path.GetFullPath(path.Trim()); folder != null; folder = Path.GetDirectoryName(folder))
                    if (Directory.Exists(folder)) return folder;
            }
            catch (ArgumentException) { }
            catch (NotSupportedException) { }
            catch (PathTooLongException) { }
            return null;
        }

        private static string ChooseModern(IntPtr parent, string folder)
        {
            var dialog = (IFileDialog)Activator.CreateInstance(Type.GetTypeFromCLSID(FileOpenDialog, true));
            IShellItem start = null, chosen = null;
            IntPtr path = IntPtr.Zero;
            try
            {
                uint options;
                dialog.GetOptions(out options);
                dialog.SetOptions(options | FolderOptions);
                dialog.SetTitle("选择安装文件夹");
                dialog.SetOkButtonLabel("选择此文件夹");
                if (folder != null)
                {
                    Guid shellItem = typeof(IShellItem).GUID;
                    if (SHCreateItemFromParsingName(folder, IntPtr.Zero, ref shellItem, out start) >= 0)
                        dialog.SetFolder(start);
                }
                int result = dialog.Show(parent);
                if (result == Cancelled) return null;
                Marshal.ThrowExceptionForHR(result);
                dialog.GetResult(out chosen);
                chosen.GetDisplayName(FileSystemPath, out path);
                return Marshal.PtrToStringUni(path);
            }
            finally
            {
                Marshal.FreeCoTaskMem(path);
                if (chosen != null) Marshal.ReleaseComObject(chosen);
                if (start != null) Marshal.ReleaseComObject(start);
                Marshal.ReleaseComObject(dialog);
            }
        }

        [DllImport("shell32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
        private static extern int SHCreateItemFromParsingName(string path, IntPtr bindContext,
            ref Guid interfaceId, [MarshalAs(UnmanagedType.Interface)] out IShellItem item);

        // Preserve the native vtable order, including the methods preceding GetResult.
        [ComImport, Guid("42F85136-DB7E-439C-85F1-E4075D135FC8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IFileDialog
        {
            [PreserveSig] int Show(IntPtr parent);
            void SetFileTypes(uint count, IntPtr filters);
            void SetFileTypeIndex(uint index);
            void GetFileTypeIndex(out uint index);
            void Advise(IntPtr events, out uint cookie);
            void Unadvise(uint cookie);
            void SetOptions(uint options);
            void GetOptions(out uint options);
            void SetDefaultFolder(IShellItem folder);
            void SetFolder(IShellItem folder);
            void GetFolder(out IShellItem folder);
            void GetCurrentSelection(out IShellItem item);
            void SetFileName([MarshalAs(UnmanagedType.LPWStr)] string name);
            void GetFileName(out IntPtr name);
            void SetTitle([MarshalAs(UnmanagedType.LPWStr)] string title);
            void SetOkButtonLabel([MarshalAs(UnmanagedType.LPWStr)] string label);
            void SetFileNameLabel([MarshalAs(UnmanagedType.LPWStr)] string label);
            void GetResult(out IShellItem item);
        }

        [ComImport, Guid("43826D1E-E718-42EE-BC55-A1E261C37BFE"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IShellItem
        {
            void BindToHandler(IntPtr context, ref Guid handler, ref Guid typeId, out IntPtr item);
            void GetParent(out IShellItem parent);
            void GetDisplayName(uint format, out IntPtr name);
        }
    }
}
