using System;
using System.Drawing;
using System.Windows.Forms;
using System.Runtime.CompilerServices;

namespace FilesMate.Setup {
// Presentation only. Validation, install ownership, process identity and all
// filesystem transactions remain in the current SetupApp / SetupCore.
internal sealed class WizardPresentation {
    static readonly ConditionalWeakTable<Form,WizardPresentation> Views = new ConditionalWeakTable<Form,WizardPresentation>();
    static readonly Color Accent=Color.FromArgb(30,128,108);
    readonly Form form;
    readonly Label heading,status,step,summary;
    readonly ListBox installs;
    readonly TextBox path;
    readonly Button browse,install,cancel,inspect,close,next,back;
    readonly ProgressBar progress;
    readonly Panel notices;
    bool review,busy;

    internal static void Attach(Form form,Label heading,ListBox installs,Label status,TextBox path,
        Button browse,Button install,Button cancel,Button inspect,Button close,string version) {
        WizardPresentation prior; if(Views.TryGetValue(form,out prior)) return;
        Views.Add(form,new WizardPresentation(form,heading,installs,status,path,browse,install,cancel,inspect,close,version));
    }
    WizardPresentation(Form f,Label h,ListBox list,Label s,TextBox p,Button b,Button go,Button quit,Button check,Button exit,string version) {
        form=f;heading=h;installs=list;status=s;path=p;browse=b;install=go;cancel=quit;inspect=check;close=exit;
        f.AutoScaleMode=AutoScaleMode.Dpi; f.Font=new Font("Microsoft YaHei UI",9F);
        f.ClientSize=new Size(780,530);f.BackColor=Color.White;f.Text="FilesMate 安装向导";
        var brand=new Panel{BackColor=Color.FromArgb(237,247,243)};brand.SetBounds(0,0,780,100);
        var name=new Label{Text="FilesMate",Font=new Font(f.Font.FontFamily,20F,FontStyle.Bold),ForeColor=Accent,AutoSize=true};name.SetBounds(28,18,400,38);
        step=new Label{AutoSize=false,ForeColor=Color.FromArgb(80,100,95)};step.SetBounds(30,62,710,25);
        brand.Controls.AddRange(new Control[]{name,step});f.Controls.Add(brand);brand.BringToFront();
        heading.SetBounds(28,118,724,30);heading.Font=new Font(f.Font.FontFamily,13F,FontStyle.Bold);
        installs.SetBounds(28,157,724,88);installs.BorderStyle=BorderStyle.FixedSingle;
        path.SetBounds(28,263,610,30);browse.SetBounds(650,261,102,32);browse.Text="更改位置…";
        summary=new Label{AutoSize=false,ForeColor=Color.FromArgb(45,55,52)};summary.SetBounds(28,157,724,116);f.Controls.Add(summary);
        notices=new Panel{AutoScroll=true,BackColor=Color.FromArgb(247,249,248)};notices.SetBounds(28,313,724,116);
        status.AutoSize=true;status.MaximumSize=new Size(688,0);status.Location=new Point(12,10);status.ForeColor=Color.FromArgb(65,75,72);
        notices.Controls.Add(status);f.Controls.Add(notices);
        inspect.SetBounds(28,442,136,32);inspect.Text="重新检查";
        close.SetBounds(176,442,240,32);close.Text="关闭 FilesMate 并继续";
        progress=new ProgressBar{Style=ProgressBarStyle.Marquee,MarqueeAnimationSpeed=22,Visible=false};progress.SetBounds(28,282,724,12);f.Controls.Add(progress);
        var line=new Panel{BackColor=Color.FromArgb(229,234,231)};line.SetBounds(0,487,780,1);f.Controls.Add(line);
        cancel.SetBounds(654,494,98,30);cancel.Text="取消";
        install.SetBounds(494,494,148,30);
        next=new Button{Text="下一步"};next.SetBounds(522,494,120,30);
        back=new Button{Text="上一步"};back.SetBounds(414,494,98,30);
        f.Controls.AddRange(new Control[]{next,back});
        foreach(var button in new[]{browse,install,cancel,inspect,close,next,back}) StyleButton(button,button==install||button==next);
        next.Click+=delegate{review=true;Refresh();};back.Click+=delegate{review=false;Refresh();};
        path.TextChanged+=delegate{if(review&&!busy)Refresh();};
        // This is a setup version label only, never a claimed install outcome.
        var versionLabel=new Label{Text=version,AutoEllipsis=true,ForeColor=Color.Gray};versionLabel.SetBounds(28,499,370,22);f.Controls.Add(versionLabel);
        Refresh();
    }
    static void StyleButton(Button b,bool primary) {
        b.FlatStyle=FlatStyle.Flat;b.FlatAppearance.BorderSize=primary?0:1;
        b.FlatAppearance.BorderColor=Color.FromArgb(218,227,222);
        b.BackColor=primary?Accent:Color.White;b.ForeColor=primary?Color.White:Color.FromArgb(40,58,50);
        b.UseVisualStyleBackColor=false;b.Cursor=Cursors.Hand;
    }
    void Refresh() {
        step.Text=busy?"1  安装位置     ›     2  确认     ›     3  正在处理":review?"1  安装位置     ›     2  确认     ›     3  安装":"1  安装位置     ›     2  确认     ›     3  安装";
        heading.Text=busy?"正在准备安装":review?"准备安装 / 更新":"选择安装位置";
        installs.Visible=!review&&!busy;path.Visible=!review&&!busy;browse.Visible=!review&&!busy;
        summary.Visible=review||busy;summary.Text="安装位置\r\n"+path.Text+"\r\n\r\n原有配置与书签会保留。";
        next.Visible=!review&&!busy;back.Visible=review&&!busy;install.Visible=review&&!busy;
        inspect.Visible=!busy;close.Visible=review&&!busy;progress.Visible=busy;
        form.AcceptButton=busy?null:review?install:next;
    }
    internal static void SetBusy(Form form,string message) {
        WizardPresentation view; if(Views.TryGetValue(form,out view)) {view.busy=true;view.status.Text=message;view.Refresh();}
    }
    internal static void SetReady(Form form,string message) {
        WizardPresentation view; if(Views.TryGetValue(form,out view)) {view.busy=false;view.status.Text=message;view.Refresh();}
    }
    internal static void StyleSuccess(Form form) {
        form.BackColor=Color.White;form.Font=new Font("Microsoft YaHei UI",9F);form.Text="FilesMate · 安装完成";
        foreach(Control c in form.Controls) {var button=c as Button;if(button!=null)StyleButton(button,true);}
    }
}
}
