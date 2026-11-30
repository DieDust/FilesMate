using System.Drawing;
using System.Windows.Forms;
namespace FilesMate.Setup {
// UI only: leaves progress mode/value and install/exit lifecycle untouched.
internal static class WizardProgressPresentation {
    internal static void StyleProgress(Form form, Label status, ProgressBar progress) {
        form.AutoScaleMode=AutoScaleMode.Dpi;
        form.Font=new Font("Microsoft YaHei UI",10F);
        form.BackColor=Color.White;
        form.ClientSize=new Size(680,270);
        var banner=new Panel { BackColor=Color.FromArgb(237,247,243) };
        banner.SetBounds(0,0,680,78);
        var title=new Label { Text="FilesMate", AutoSize=true,
            Font=new Font(form.Font.FontFamily,18F,FontStyle.Bold),
            ForeColor=Color.FromArgb(30,128,108) };
        title.SetBounds(26,20,400,36);banner.Controls.Add(title);
        form.Controls.Add(banner);
        status.AutoSize=false;status.TextAlign=ContentAlignment.TopLeft;
        status.ForeColor=Color.FromArgb(55,70,63);
        status.Font=form.Font;status.SetBounds(28,102,624,95);
        // Separate the existing two statements, without inventing completion or percent.
        if(status.Text.IndexOf("\r\n\r\n")<0)
            status.Text=status.Text.Replace("\r\n","\r\n\r\n");
        progress.SetBounds(28,220,624,12);
        status.BringToFront();progress.BringToFront();
    }
}
}
