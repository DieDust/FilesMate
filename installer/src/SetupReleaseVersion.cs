using System;
using System.Globalization;
using System.IO;
using System.Text.RegularExpressions;

namespace FilesMate.Setup
{
    internal static class SetupReleaseVersion
    {
        private static readonly Regex PolishVersion = new Regex(
            @"\A([0-9]{1,9})\.([0-9]{1,9})\.([0-9]{1,9})-test-beta\.([0-9]{8})\.polish([0-9]{1,9})\z",
            RegexOptions.CultureInvariant);

        internal static void RequireNotOlder(string installed, string package)
        {
            RequireOrdered(ReleaseOrder(installed), ReleaseOrder(package), installed, package);
        }

        internal static void RequireAutomaticUpgrade(string installed, string package)
        {
            if (RequireOrdered(PolishOrder(installed), PolishOrder(package), installed, package) == 0)
                throw new InvalidDataException("应用内更新需要更新的版本。");
        }

        private static int RequireOrdered(uint[] installedOrder, uint[] packageOrder, string installed, string package)
        {
            if (installedOrder == null || packageOrder == null)
                throw new InvalidDataException("无法确认当前安装与安装包的版本顺序。请核对 FilesMate 版本并使用适用的安装包。");
            for (int i = 0; i < installedOrder.Length; i++)
            {
                if (packageOrder[i] < installedOrder[i]) throw new DowngradeException(installed, package);
                if (packageOrder[i] > installedOrder[i]) return 1;
            }
            return 0;
        }

        private static uint[] ReleaseOrder(string value)
        {
            // These previously qualified releases used a suffix other than Polish.
            // Setup still requires their exact file tables before replacement.
            switch (value)
            {
                case "0.1.0-test-beta.20261120.prod36-importfix01": return PolishOrder("0.1.0-test-beta.20261120.polish36");
                case "0.1.0-test-beta.20261123.body64": return PolishOrder("0.1.0-test-beta.20261123.polish64");
                case "0.1.0-test-beta.20261123.delete65": return PolishOrder("0.1.0-test-beta.20261123.polish65");
                case "0.1.0-test-beta.20261125.menu121-pin124": return PolishOrder("0.1.0-test-beta.20261125.polish124");
                case "0.1.0-test-beta.20261125.search-card-date126": return PolishOrder("0.1.0-test-beta.20261125.polish126");
                default: return PolishOrder(value);
            }
        }

        private static uint[] PolishOrder(string value)
        {
            var match = PolishVersion.Match(value ?? "");
            DateTime date;
            if (!match.Success || !DateTime.TryParseExact(match.Groups[4].Value, "yyyyMMdd",
                CultureInfo.InvariantCulture, DateTimeStyles.None, out date) || date.Year < 2000)
                return null;
            var fields = new uint[5];
            for (int i = 0; i < fields.Length; i++)
                fields[i] = UInt32.Parse(match.Groups[i + 1].Value, CultureInfo.InvariantCulture);
            return fields;
        }

        internal sealed class DowngradeException : IOException
        {
            internal DowngradeException(string installed, string package)
                : base(DowngradeMessage(installed, package)) {}
        }

        private static string DowngradeMessage(string installed, string package)
        {
            var language = CultureInfo.CurrentUICulture;
            if (language.TwoLetterISOLanguageName == "zh")
            {
                if (language.Name.StartsWith("zh-Hant", StringComparison.OrdinalIgnoreCase)
                    || language.Name == "zh-TW" || language.Name == "zh-HK" || language.Name == "zh-MO")
                    return "已取消降級。已安裝版本為 " + installed + "，安裝套件版本為 " + package + "。請使用相同或更新版本的安裝套件。";
                return "已取消降级。已安装版本为 " + installed + "，安装包版本为 " + package + "。请使用相同或更新版本的安装包。";
            }
            if (language.TwoLetterISOLanguageName == "ja")
                return "ダウングレードを中止しました。インストール済みのバージョンは " + installed +
                    "、セットアップのバージョンは " + package + " です。同じバージョンか新しいバージョンのセットアップを使用してください。";
            return "Downgrade cancelled. Installed version: " + installed + ". Setup version: " + package +
                ". Use an installer for the same version or a newer one.";
        }
    }
}
