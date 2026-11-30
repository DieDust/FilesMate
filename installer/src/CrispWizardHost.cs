using System;
using System.Drawing;
using System.Windows.Forms;
using System.Threading.Tasks;
using System.Threading;
using System.Runtime.InteropServices;
using System.Collections.Generic;
namespace FilesMate.Setup {
internal sealed class WizardTarget {
 internal string Path, Label;
 public override string ToString(){return Label;}
}
internal sealed class WizardReview {
 internal string Path, ExistingVersion, Profile;
 internal bool Update {get{return ExistingVersion!=null;}}
}
internal sealed class WizardCallbacks {
 internal Func<string,WizardReview> Inspect;
 internal Func<WizardReview,CancellationToken,Task> Prepare;
 internal Func<string,CancellationToken,Action,string> Install;
 internal Action<string,string> Launch;
 internal Action<string,int,int,int> Observe;
}
// UI orchestration only. Callbacks retain installation and ownership policy.
internal sealed class CrispWizardHost:Form {
 enum Stage { Location, Review, Waiting, Installing, Complete, Cancelled, Failed }
 Stage stage=Stage.Location;
 readonly WizardCallbacks callbacks; readonly string version;
 readonly Label brand=new Label(), step=new Label(), title=new Label(), body=new Label(), detailLabel=new Label();
 readonly TextBox path=new TextBox(),details=new TextBox(),targetPath=new TextBox();
 readonly Label targetLabel=new Label();
 readonly PathWell targetWell=new PathWell();
 readonly ReviewPath reviewPath=new ReviewPath();
 CancellationTokenSource operation;
 bool committing;
 Size clippedSize;
 int clippedDpi;
 bool compactReview, compactStatus, layingOutCard;
 int compactDpi;
 readonly string wizardCaption;
 static readonly Color ReviewInk=Color.FromArgb(26,26,26), ReviewMuted=Color.FromArgb(93,93,93),
  ReviewAccent=Color.FromArgb(0,95,184), ReviewBorder=Color.FromArgb(216,216,216);
 static System.Drawing.Drawing2D.GraphicsPath RoundRect(Rectangle r,int radius){
  var p=new System.Drawing.Drawing2D.GraphicsPath();int d=Math.Max(1,Math.Min(2*radius,Math.Min(r.Width,r.Height)));
  p.AddArc(r.X,r.Y,d,d,180,90);p.AddArc(r.Right-d,r.Y,d,d,270,90);
  p.AddArc(r.Right-d,r.Bottom-d,d,d,0,90);p.AddArc(r.X,r.Bottom-d,d,d,90,90);p.CloseFigure();return p;
 }
 sealed class RoundedProgress:Control {
  readonly System.Windows.Forms.Timer animation=new System.Windows.Forms.Timer { Interval=24 };
  readonly System.Diagnostics.Stopwatch elapsed=new System.Diagnostics.Stopwatch();

  internal RoundedProgress(){
   TabStop=false;AccessibleRole=AccessibleRole.ProgressBar;AccessibleName="更新进度";
   SetStyle(ControlStyles.UserPaint|ControlStyles.AllPaintingInWmPaint|ControlStyles.OptimizedDoubleBuffer|ControlStyles.ResizeRedraw,true);
   animation.Tick+=delegate{Invalidate();};
  }
  internal void SetRunning(bool running){
   Visible=running;
   bool animate=running&&SystemInformation.IsMenuAnimationEnabled&&!SystemInformation.HighContrast;
   if(animate&&!animation.Enabled){elapsed.Restart();animation.Start();}
   else if(!animate&&animation.Enabled){animation.Stop();elapsed.Reset();}
   Invalidate();
  }
  protected override void OnPaint(PaintEventArgs e){
   if(Width<3||Height<3)return;
   e.Graphics.SmoothingMode=System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
   var track=new Rectangle(0,0,Width-1,Height-1);
   var trackColor=SystemInformation.HighContrast?SystemColors.Control:Color.FromArgb(226,233,241);
   var fillColor=SystemInformation.HighContrast?SystemColors.Highlight:ReviewAccent;
   int radius=Math.Max(1,track.Height/2), length=Math.Max(track.Height,track.Width/4);
   int x=animation.Enabled?(int)((track.Width+length)*(elapsed.ElapsedMilliseconds%1450)/1450)-length:(track.Width-length)/2;
   using(var outline=RoundRect(track,radius))
   using(var trackBrush=new SolidBrush(trackColor))
   using(var fillBrush=new SolidBrush(fillColor)){
    e.Graphics.FillPath(trackBrush,outline);
    var state=e.Graphics.Save();
    e.Graphics.SetClip(outline);
    using(var segment=RoundRect(new Rectangle(x,0,length,track.Height),radius))
     e.Graphics.FillPath(fillBrush,segment);
    e.Graphics.Restore(state);
   }
  }
  protected override void Dispose(bool disposing){if(disposing)animation.Dispose();base.Dispose(disposing);}
 }
 sealed class PathWell:Panel {
  internal int Radius;
  internal PathWell(){
   SetStyle(ControlStyles.UserPaint|ControlStyles.AllPaintingInWmPaint|ControlStyles.OptimizedDoubleBuffer,true);
  }
  protected override void OnPaint(PaintEventArgs e){
   base.OnPaint(e);
   if(Width<2||Height<2)return;
   e.Graphics.SmoothingMode=System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
   using(var outline=RoundRect(new Rectangle(0,0,Width-1,Height-1),Radius))
   using(var pen=new Pen(SystemInformation.HighContrast?SystemColors.WindowText:ReviewBorder))
    e.Graphics.DrawPath(pen,outline);
  }
 }
 // A static path surface; the exact selectable path also remains in Details.
 sealed class ReviewPath:Control {
  List<string> lines=new List<string>();
  int padding=10, vertical=7;
  public ReviewPath(){SetStyle(ControlStyles.UserPaint|ControlStyles.AllPaintingInWmPaint|ControlStyles.OptimizedDoubleBuffer,true);
   TabStop=false;AccessibleRole=AccessibleRole.StaticText;}
  static readonly TextFormatFlags Flags=TextFormatFlags.NoPadding|TextFormatFlags.NoPrefix|TextFormatFlags.SingleLine;
  int TextWidth(string t){return TextRenderer.MeasureText(t,Font,new Size(Int32.MaxValue,Int32.MaxValue),Flags).Width;}
  public int MeasurePath(int width,int scale,string value){
   padding=Math.Max(2,10*scale/96);vertical=Math.Max(2,7*scale/96);
   int available=Math.Max(1,width-2*padding);lines.Clear();AccessibleName="安装位置 "+value;
   int at=0;while(at<value.Length && lines.Count<4){
    int lo=1,hi=Math.Min(512,value.Length-at);
    while(lo<hi){int mid=(lo+hi+1)/2;if(TextWidth(value.Substring(at,mid))<=available)lo=mid;else hi=mid-1;}
    int count=lo;
    if(at+count<value.Length && lines.Count<3){
     int split=value.LastIndexOf((char)92,at+count-1,count);if(split>=at+count/3)count=split-at+1;
    }
    if(at+count<value.Length&&count>1&&Char.IsHighSurrogate(value[at+count-1]))count--;
    if(lines.Count==3&&at+count<value.Length){
     string tail=value.Substring(Math.Max(at,value.Length-512));
     while(tail.Length>1&&TextWidth("…"+tail)>available){int skip=Char.IsSurrogatePair(tail,0)?2:1;tail=tail.Substring(skip);}
     lines.Add("…"+tail);break;
    }
    lines.Add(value.Substring(at,count));at+=count;
   }
   Text=value;Invalidate();return vertical*2+Math.Max(1,lines.Count)*Font.Height;
  }
  protected override void OnPaint(PaintEventArgs e){
   e.Graphics.SmoothingMode=System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
   var box=new Rectangle(0,0,Width-1,Height-1);if(box.Width<2||box.Height<2)return;
   using(var shape=RoundRect(box,Math.Max(2,padding/2)))using(var fill=new SolidBrush(SystemInformation.HighContrast?SystemColors.Window:Color.FromArgb(246,246,246)))
   using(var pen=new Pen(SystemInformation.HighContrast?SystemColors.WindowText:ReviewBorder)){e.Graphics.FillPath(fill,shape);e.Graphics.DrawPath(pen,shape);}
   int y=vertical;foreach(string line in lines){TextRenderer.DrawText(e.Graphics,line,Font,new Point(padding,y),
    SystemInformation.HighContrast?SystemColors.WindowText:ReviewInk,Flags);y+=Font.Height;}
  }
 }
 sealed class ReviewButton:Button {
  internal bool Compact,Primary;bool hot,pressed;
  protected override void OnMouseEnter(EventArgs e){hot=true;Invalidate();base.OnMouseEnter(e);}
  protected override void OnMouseLeave(EventArgs e){pressed=false;hot=false;Invalidate();base.OnMouseLeave(e);}
  protected override void OnMouseDown(MouseEventArgs e){pressed=true;Invalidate();base.OnMouseDown(e);}
  protected override void OnMouseUp(MouseEventArgs e){pressed=false;Invalidate();base.OnMouseUp(e);}
  protected override void OnGotFocus(EventArgs e){base.OnGotFocus(e);Invalidate();}
  protected override void OnLostFocus(EventArgs e){base.OnLostFocus(e);Invalidate();}
  protected override void OnPaint(PaintEventArgs e){
   if(!Compact||SystemInformation.HighContrast){base.OnPaint(e);return;}
   e.Graphics.Clear(Parent.BackColor);e.Graphics.SmoothingMode=System.Drawing.Drawing2D.SmoothingMode.AntiAlias;
   int inset=Math.Max(2,Height/14);var box=new Rectangle(inset,inset,Width-2*inset-1,Height-2*inset-1);
   if(box.Width<2||box.Height<2)return;
   Color fill=Primary?(pressed?Color.FromArgb(0,70,140):hot?Color.FromArgb(0,82,160):ReviewAccent):
    (pressed?Color.FromArgb(227,227,227):hot?Color.FromArgb(240,240,240):Color.White);
   if(!Enabled)fill=Color.FromArgb(244,246,249);
   using(var shape=RoundRect(box,Math.Max(3,Height/7)))using(var brush=new SolidBrush(fill))
   using(var pen=new Pen(Primary?fill:ReviewBorder)){e.Graphics.FillPath(brush,shape);e.Graphics.DrawPath(pen,shape);}
   TextRenderer.DrawText(e.Graphics,Text,Font,box,!Enabled?ReviewMuted:Primary?Color.White:ReviewInk,TextFormatFlags.HorizontalCenter|TextFormatFlags.VerticalCenter|TextFormatFlags.SingleLine);
   if(Enabled && Focused && ShowFocusCues){
    var indicator=Rectangle.Inflate(box,-Math.Max(2,inset),-Math.Max(2,inset));
    if(indicator.Width>2 && indicator.Height>2){
     using(var path=RoundRect(indicator,Math.Max(2,Height/9)))
     using(var pen=new Pen(Primary?Color.White:ReviewAccent,Math.Max(1,inset/2))){e.Graphics.DrawPath(pen,path);}
    }
   }
  }
 }

 WizardReview reviewed; readonly ComboBox choices=new ComboBox();
 readonly Button browse=new Button(); readonly ReviewButton next=new ReviewButton(),back=new ReviewButton(),cancel=new ReviewButton(),detail=new ReviewButton();
 readonly CheckBox launch=new CheckBox(); readonly RoundedProgress progress=new RoundedProgress(); readonly Panel line=new Panel();
 bool expanded,committed; string selected,retained,error; int dpi=96; readonly List<Font> fonts=new List<Font>();
 static readonly Color Blue=Color.FromArgb(43,99,217), Ink=Color.FromArgb(30,41,59),Muted=Color.FromArgb(91,105,123);
 internal CrispWizardHost(string initial,string version,IEnumerable<WizardTarget> targets,WizardCallbacks callbacks) {
  this.callbacks=callbacks;this.version=version;AutoScaleMode=AutoScaleMode.None;
  StartPosition=FormStartPosition.CenterScreen;FormBorderStyle=FormBorderStyle.FixedDialog;MaximizeBox=false;MinimizeBox=false;BackColor=Color.White;
  path.Text=initial;path.AccessibleName="安装位置";choices.DropDownStyle=ComboBoxStyle.DropDownList;
  foreach(var t in targets)choices.Items.Add(t);
  wizardCaption=choices.Items.Count>0?"FilesMate 更新":"FilesMate 安装";
  Text=wizardCaption;AccessibleName=wizardCaption;
  choices.SelectedIndexChanged+=delegate{var t=choices.SelectedItem as WizardTarget;if(t!=null){path.Text=t.Path;next.Enabled=true;}};
  path.TextChanged+=delegate{
   if(stage!=Stage.Location)return;
   if(choices.Items.Count==0)next.Enabled=!String.IsNullOrWhiteSpace(path.Text);
   if(expanded)UpdateDetails(true);
  };
  if(choices.Items.Count==1){choices.SelectedIndex=0;reviewed=callbacks.Inspect(initial);selected=reviewed.Path;stage=Stage.Review;}
  brand.Text="FilesMate";brand.ForeColor=Blue;step.ForeColor=Muted;title.ForeColor=Ink;body.ForeColor=Muted;
  foreach(var l in new[]{brand,step,title,body,detailLabel}){l.AutoSize=false;l.UseCompatibleTextRendering=false;}
  targetLabel.Text="安装目标";targetLabel.ForeColor=Muted;targetLabel.UseCompatibleTextRendering=false;
  targetPath.ReadOnly=true;targetPath.Multiline=true;targetPath.WordWrap=true;targetPath.TabStop=false;
  targetPath.AccessibleName="安装目标（可复制）";targetPath.BackColor=SystemColors.Window;targetPath.BorderStyle=BorderStyle.None;
  targetWell.BackColor=SystemColors.Window;targetWell.Controls.Add(targetPath);
  path.BorderStyle=BorderStyle.FixedSingle;details.ReadOnly=true;details.Multiline=true;details.ScrollBars=ScrollBars.Both;details.WordWrap=false;details.BorderStyle=BorderStyle.FixedSingle;
  browse.Text="选择文件夹…";browse.Click+=delegate{
   string chosen=InstallFolderPicker.Choose(this,path.Text);
   if(!String.IsNullOrWhiteSpace(chosen))path.Text=chosen;
  };
  next.Click+=async delegate{await Advance();};back.Text="返回";back.Click+=delegate{stage=Stage.Location;error=null;Render();};
  cancel.Text="取消";cancel.Click+=delegate{if(Busy)RequestCancellation();else Close();};detail.Text="查看详情";detail.Click+=delegate{expanded=!expanded;Render();};
  launch.Text="完成后启动 FilesMate";launch.Checked=false;launch.UseCompatibleTextRendering=false;
  line.BackColor=Color.FromArgb(227,232,240);
  foreach(var b in new[]{browse,next,back,cancel,detail}){b.FlatStyle=FlatStyle.Flat;b.FlatAppearance.BorderColor=Color.FromArgb(213,221,232);b.BackColor=Color.White;b.ForeColor=Ink;b.UseVisualStyleBackColor=false;}
  next.BackColor=Blue;next.ForeColor=Color.White;next.FlatAppearance.BorderSize=0;
  Controls.AddRange(new Control[]{brand,step,title,body,choices,path,browse,targetLabel,targetWell,detailLabel,details,launch,progress,line,detail,back,cancel,next});
  Controls.Add(reviewPath);reviewPath.Visible=false;next.Primary=true;
  ClientSize=new Size(680,480);Render();
 }
 bool Busy {get{return stage==Stage.Waiting||stage==Stage.Installing;}}
 bool Cancelling {get{return operation!=null&&operation.IsCancellationRequested;}}
 bool MayCancel {get{return Busy&&operation!=null&&!committing&&!Cancelling;}}
 void RequestCancellation(){if(MayCancel){operation.Cancel();Render();}}
 protected override void OnShown(EventArgs e){base.OnShown(e);ApplyDpi((int)GetDpiForWindow(Handle));Render();}
 protected override void OnFormClosing(FormClosingEventArgs e){
  if(Busy){e.Cancel=true;if(e.CloseReason==CloseReason.UserClosing)RequestCancellation();}
  base.OnFormClosing(e);
 }
 void SetCardCorners(){
  if(!IsHandleCreated)return;
  int preference=compactReview||compactStatus?2:0;
  if(DwmSetWindowAttribute(Handle,33,ref preference,sizeof(int))>=0 || preference==0){
   if(Region!=null)Region=null;
   return;
  }
  if(Width<2||Height<2||(Region!=null&&clippedSize==Size&&clippedDpi==dpi))return;
  using(var outline=RoundRect(new Rectangle(Point.Empty,Size),S(12)))Region=new Region(outline);
  clippedSize=Size;
  clippedDpi=dpi;
 }
 void PlaceTargetPath(int left,int top,int width,int height){
  int horizontal=S(9),vertical=S(5);
  targetWell.Radius=S(8);
  targetWell.SetBounds(left,top,width,height);
  targetPath.SetBounds(horizontal,vertical,Math.Max(1,width-2*horizontal),Math.Max(1,height-2*vertical));
 }
 protected override void WndProc(ref Message m){if(m.Msg==0x02E0){var r=(RECT)Marshal.PtrToStructure(m.LParam,typeof(RECT));ApplyDpi((int)(m.WParam.ToInt64()&65535));Bounds=Rectangle.FromLTRB(r.Left,r.Top,r.Right,r.Bottom);Render();m.Result=IntPtr.Zero;return;}base.WndProc(ref m);}
 int S(int x){return (int)Math.Round(x*dpi/96.0);}
 void B(Control c,int x,int y,int w,int h){c.SetBounds(S(x),S(y),S(w),S(h));}
 void ApplyDpi(int value){dpi=value>0?value:96;SuspendLayout();var prior=fonts.ToArray();fonts.Clear();Font normal=new Font("Microsoft YaHei UI",S(14),FontStyle.Regular,GraphicsUnit.Pixel);fonts.Add(normal);Font=normal;
  foreach(Control c in Controls)c.Font=normal;
  Font large=new Font("Microsoft YaHei UI",S(24),FontStyle.Bold,GraphicsUnit.Pixel);fonts.Add(large);brand.Font=large;
  Font heading=new Font("Microsoft YaHei UI",S(20),FontStyle.Bold,GraphicsUnit.Pixel);fonts.Add(heading);title.Font=heading;
  if(!compactReview&&!compactStatus)ClientSize=new Size(S(680),S(480));LayoutControls();ResumeLayout();foreach(var f in prior)f.Dispose();
 }
 void LayoutControls(){
  if(compactReview){LayoutReview();return;}
  if(compactStatus){LayoutStatus();return;}
  B(brand,32,24,400,38);B(step,32,66,616,24);B(title,32,114,616,34);B(body,32,159,616,52);
  B(choices,32,232,616,30);B(path,32,276,508,32);B(browse,552,273,96,34);
  if (stage == Stage.Location && choices.Items.Count == 0) {
   B(path,32,224,476,32);B(browse,520,222,128,34);
  }
  B(targetLabel,32,218,616,22);PlaceTargetPath(S(32),S(243),S(616),S(32));B(progress,32,278,616,10);B(launch,32,275,616,25);B(detailLabel,32,303,616,20);B(details,32,326,616,82);
  B(line,0,424,680,1);B(detail,32,438,104,30);B(back,322,438,92,30);B(cancel,426,438,92,30);B(next,530,438,118,30);
 }
 protected override void OnClientSizeChanged(EventArgs e){
  base.OnClientSizeChanged(e);
  if(layingOutCard)return;
  if(compactReview)LayoutReview();
  else if(compactStatus)LayoutStatus();
  SetCardCorners();
 }
 void LayoutReview(){
  if(layingOutCard)return;layingOutCard=true;
  try {
   int width=ClientSize.Width;
   if(compactDpi!=dpi){
    int available=Screen.FromControl(this).WorkingArea.Width-(Width-ClientSize.Width)-S(16);
    width=Math.Max(S(240),Math.Min(S(560),available));compactDpi=dpi;
   }
   int pad=Math.Min(S(24),width/12),content=Math.Max(1,width-2*pad),y=S(18);
   int heading=Math.Max(S(30),title.Font.Height+S(4));title.SetBounds(pad,y,content,heading);y+=heading+S(5);
   var textFlags=TextFormatFlags.WordBreak|TextFormatFlags.NoPadding|TextFormatFlags.NoPrefix;
   int description=TextRenderer.MeasureText(body.Text,body.Font,new Size(content,Int32.MaxValue),textFlags).Height+S(3);
   body.SetBounds(pad,y,content,description);y+=description+S(16);
   int labelHeight=targetLabel.Font.Height+S(3);targetLabel.SetBounds(pad,y,content,labelHeight);y+=labelHeight+S(4);
   int pathHeight=reviewPath.MeasurePath(content,dpi,selected??"");reviewPath.SetBounds(pad,y,content,pathHeight);y+=pathHeight;
   if(expanded){y+=S(12);detailLabel.SetBounds(pad,y,content,labelHeight);y+=labelHeight+S(4);
    int dh=Math.Max(S(74),details.Font.Height*3+S(10));details.SetBounds(pad,y,content,dh);y+=dh;}
   var desired=new Size(width,LayoutCardFooter(width,pad,y,choices.Items.Count>1?3:2));
   if(ClientSize!=desired)ClientSize=desired;
  }finally{layingOutCard=false;}
 }
 void LayoutStatus(){
  layingOutCard=true;
  try {
   int available=Screen.FromControl(this).WorkingArea.Width-(Width-ClientSize.Width)-S(16);
   int width=Math.Max(S(240),Math.Min(S(560),available));
   int pad=Math.Min(S(24),width/12),content=width-2*pad,y=S(20);
   var measure=new Size(content,0);
   int headingHeight=title.GetPreferredSize(measure).Height+S(4);
   title.SetBounds(pad,y,content,headingHeight);y+=headingHeight+S(6);
   int bodyHeight=body.GetPreferredSize(measure).Height+S(4);
   body.SetBounds(pad,y,content,bodyHeight);y+=bodyHeight;
   int labelHeight=targetLabel.Font.Height+S(3);
   if(selected!=null){
    y+=S(14);targetLabel.SetBounds(pad,y,content,labelHeight);y+=labelHeight+S(4);
    int naturalHeight=targetPath.GetPreferredSize(new Size(Math.Max(1,content-2*S(9)),0)).Height+2*S(5);
    int pathHeight=Math.Max(S(30),Math.Min(S(104),naturalHeight));
    targetPath.ScrollBars=naturalHeight>pathHeight?ScrollBars.Vertical:ScrollBars.None;
    PlaceTargetPath(pad,y,content,pathHeight);y+=pathHeight;
   }
   if(Busy){
    y+=S(12);progress.SetBounds(pad,y,content,S(8));y+=progress.Height+S(14);
    line.SetBounds(0,y,width,Math.Max(1,S(1)));y+=S(9);
    int buttonWidth=S(88),buttonHeight=Math.Max(S(36),cancel.Font.Height+S(12));
    cancel.SetBounds(width-pad-buttonWidth,y,buttonWidth,buttonHeight);
    y+=buttonHeight+S(12);
   }else{
    if(stage==Stage.Complete){
     y+=S(10);launch.SetBounds(pad,y,content,launch.Font.Height+S(6));y+=launch.Height;
    }
    if(expanded){
     y+=S(12);detailLabel.SetBounds(pad,y,content,labelHeight);y+=labelHeight+S(4);
     details.SetBounds(pad,y,content,Math.Max(S(78),details.Font.Height*4+S(8)));y+=details.Height;
    }
    y=LayoutCardFooter(width,pad,y,stage==Stage.Complete||stage==Stage.Cancelled?1:choices.Items.Count>1?3:2);
   }
   var desired=new Size(width,y);if(ClientSize!=desired)ClientSize=desired;
  }finally{layingOutCard=false;}
 }
 int LayoutCardFooter(int width,int pad,int y,int rightActions){
  y+=S(16);line.SetBounds(0,y,width,Math.Max(1,S(1)));y+=S(9);
  int content=width-2*pad,gap=S(6),height=Math.Max(S(36),next.Font.Height+S(12));
  int buttonWidth=Math.Min(S(88),(content-rightActions*gap)/(rightActions+1));
  int detailWidth=Math.Min(S(96),content-rightActions*(buttonWidth+gap));
  if(detailWidth<TextRenderer.MeasureText(detail.Text,detail.Font).Width+S(8)){
   detail.SetBounds(pad,y,Math.Min(S(110),content),height);y+=height+gap;
   buttonWidth=Math.Min(S(88),(content-(rightActions-1)*gap)/rightActions);
  }else{detail.SetBounds(pad,y,detailWidth,height);}
  next.SetBounds(width-pad-buttonWidth,y,buttonWidth,height);
  if(rightActions>1)cancel.SetBounds(next.Left-gap-buttonWidth,y,buttonWidth,height);
  if(rightActions>2)back.SetBounds(cancel.Left-gap-buttonWidth,y,buttonWidth,height);
  return y+height+S(12);
 }
 void Render(){SuspendLayout();bool location=stage==Stage.Location,review=stage==Stage.Review,complete=stage==Stage.Complete,cancelled=stage==Stage.Cancelled,failed=stage==Stage.Failed;
  bool update=reviewed!=null&&reviewed.Update;bool wasReview=compactReview,wasStatus=compactStatus;
  compactReview=review&&update;compactStatus=Busy||complete||cancelled||failed;
  bool card=compactReview||compactStatus;
  brand.Visible=step.Visible=!card;reviewPath.Visible=compactReview;
  if(wasReview&&!compactReview)compactDpi=0;
  if((wasReview||wasStatus)&&!card)ClientSize=new Size(S(680),S(480));
  foreach(var button in new[]{detail,back,cancel,next}){button.Compact=card;button.Invalidate();}
  title.ForeColor=compactReview?ReviewInk:Ink;body.ForeColor=targetLabel.ForeColor=compactReview?ReviewMuted:Muted;
  targetLabel.Visible=!location&&selected!=null;
  targetWell.Visible=!compactReview&&!location&&selected!=null;
  bool resetPath=targetPath.Text!=(selected??"") || (compactStatus&&!wasStatus);
  if(resetPath)targetPath.Text=selected??"";
  bool fresh = choices.Items.Count == 0;
  choices.Visible=location&&choices.Items.Count>1;
  path.Visible=browse.Visible=location&&fresh;
  next.Enabled=!location||(fresh?!String.IsNullOrWhiteSpace(path.Text):choices.SelectedIndex>=0);
  progress.SetRunning(Busy);line.Visible=true;launch.Visible=complete;
  back.Visible=(review&&fresh)||(review||failed)&&choices.Items.Count>1;
  cancel.Visible=!complete&&!cancelled;cancel.Enabled=!Busy||MayCancel;
  next.Visible=!Busy;detail.Visible=!Busy;detail.Enabled=!Busy;
  next.Text=location?"下一步":review?(update?"更新":"安装"):complete?"完成":cancelled?"\u5173\u95ed":"返回";
  step.Text=location?"1  安装位置":review?(update?"2  确认更新":"2  确认安装"):complete?"安装完成":failed?"需要处理":"正在安装";
  title.Text=location?"安装 FilesMate":review?(update?"确认更新 FilesMate":"确认安装 FilesMate"):stage==Stage.Waiting?"正在安全关闭 FilesMate":stage==Stage.Installing?"正在安装":complete?"FilesMate 已安装":"尚未完成安装";
  body.Text=location?(fresh?"可用推荐位置，也可选择或新建一个空文件夹。":"已找到已有安装，可在原位置更新。"):
   review?(update?"点击更新后，将请求上列安装中的 FilesMate 正常退出。\r\n不会强制结束；原有配置、索引和书签保留。":"将 FilesMate 安装到下方目录。"):stage==Stage.Waiting?"正在等待程序保存状态并退出。\r\n后台任务未结束时不会开始替换文件。":stage==Stage.Installing?(update?"正在校验并更新程序文件。":"正在校验并安装程序文件。")+"\r\n请保持此窗口打开，完成后会通知你。":complete?(update?"更新完成。原有配置和索引已保留。":"FilesMate 安装完成。"):"无法继续。展开详情查看原因。";
  if(Busy)title.Text=update?"FilesMate 正在更新":"FilesMate 正在安装";
  if(Busy&&Cancelling){
   title.Text=update?"\u6b63\u5728\u53d6\u6d88\u66f4\u65b0":"\u6b63\u5728\u53d6\u6d88\u5b89\u88c5";
   body.Text="\u6b63\u5728\u7ed3\u675f\u7b49\u5f85\u5e76\u64a4\u9500\u5df2\u6267\u884c\u7684\u5b89\u88c5\u6b65\u9aa4\uff0c\u8bf7\u7a0d\u5019\u3002";
  }else if(committing&&Busy){
   body.Text="\u6b63\u5728\u63d0\u4ea4\u66f4\u65b0\u8bb0\u5f55\uff0c\u8bf7\u7a0d\u5019\u3002";
  }else if(cancelled){
   title.Text=update?"\u66f4\u65b0\u5df2\u53d6\u6d88":"\u5b89\u88c5\u5df2\u53d6\u6d88";
   body.Text="\u672c\u6b21\u5b89\u88c5\u672a\u63d0\u4ea4\u3002";
  }
  AccessibleName=compactStatus?title.Text:wizardCaption;
  if(compactReview){title.Text="更新 FilesMate";body.Text="更新前将正常关闭此目录中的 FilesMate，并保留现有设置、索引和书签。";
   targetLabel.Text="安装位置";targetWell.Visible=false; targetLabel.Visible=true;}
  else{targetLabel.Text="安装目标";}
  if(location&&!fresh){title.Text="选择已验证的安装";body.Text="发现多个同渠道原安装。请选择要更新的版本及位置。";}
  if(failed&&error!=null)body.Text=error;
  if(complete&&error!=null)body.Text="安装已成功，但程序未启动。可稍后从快捷方式打开。";
  detailLabel.Text="安装详情（可选择并复制）";detailLabel.Visible=expanded;details.Visible=expanded;
  UpdateDetails(location);
  if(location){targetWell.Visible=false;targetLabel.Visible=false;}
  detail.Text=expanded?"收起详情":"查看详情";AcceptButton=Busy?null:next;CancelButton=cancel.Enabled&&!complete&&!cancelled?cancel:null;
  cancel.DialogResult=DialogResult.None;LayoutControls();SetCardCorners();
  if(compactReview&&!wasReview)ActiveControl=next;
  if(resetPath){targetPath.Select(0,0);if(targetPath.IsHandleCreated)targetPath.ScrollToCaret();}
  ResumeLayout();
  if(IsHandleCreated&&callbacks.Observe!=null)callbacks.Observe(stage.ToString()+" hwnd="+Handle.ToInt64()+" window_pmv2="+AreDpiAwarenessContextsEqual(GetWindowDpiAwarenessContext(Handle),new IntPtr(-4)),dpi,ClientSize.Width,ClientSize.Height);
 }
 void UpdateDetails(bool editing){
  details.Text="版本："+version+"\r\n程序："+(editing?path.Text:(selected??path.Text))+(retained==null?"":"\r\n配置："+retained)+(error==null?"":"\r\n说明："+error);
 }
 async Task Advance(){if(Busy)return;
  if(stage==Stage.Location){selected=path.Text.Trim();try{reviewed=callbacks.Inspect(selected);selected=reviewed.Path;expanded=false;stage=Stage.Review;}catch(Exception ex){reviewed=null;error=ex.Message;expanded=false;stage=Stage.Failed;}Render();return;}
  if(stage==Stage.Failed&&choices.Items.Count==0){stage=Stage.Location;selected=null;reviewed=null;error=null;expanded=false;Render();return;}
  if(stage==Stage.Failed||stage==Stage.Cancelled){Close();return;}
  if(stage==Stage.Complete){if(committed&&launch.Checked){try{callbacks.Launch(selected,retained);}catch(Exception ex){error=ex.Message;expanded=false;launch.Checked=false;Render();return;}}Close();return;}
  operation=new CancellationTokenSource();
  CancellationToken token=operation.Token;
  stage=reviewed.Update?Stage.Waiting:Stage.Installing;expanded=false;Render();
  try{
   await callbacks.Prepare(reviewed,token);
   token.ThrowIfCancellationRequested();
   stage=Stage.Installing;Render();
   var done=new TaskCompletionSource<string>();
   var worker=new Thread(()=>{
    try{
     done.SetResult(callbacks.Install(selected,token,()=>
      Invoke((Action)(()=>{committing=true;Render();}))));
    }catch(Exception ex){done.SetException(ex);}
   });
   worker.IsBackground=false;worker.SetApartmentState(ApartmentState.STA);worker.Start();
   retained=await done.Task;committed=true;launch.Checked=!reviewed.Update;stage=Stage.Complete;
  }catch(OperationCanceledException ex){
   stage=token.IsCancellationRequested?Stage.Cancelled:Stage.Failed;
   error=stage==Stage.Cancelled?null:ex.Message;
  }catch(Exception ex){
    string step = stage == Stage.Waiting ? "等待旧版退出" : committing ? "提交安装更新" : "校验和安装文件";
    error = step + "失败。\r\n" + ex.Message +
     (ex.InnerException == null ? "" : "\r\n" + ex.InnerException.Message);
   stage=Stage.Failed;
  }finally{
   operation.Dispose();operation=null;committing=false;Render();
  }
 }
 protected override void Dispose(bool disposing){base.Dispose(disposing);if(disposing){foreach(var f in fonts)f.Dispose();fonts.Clear();}}
 [StructLayout(LayoutKind.Sequential)]struct RECT{public int Left,Top,Right,Bottom;}
 [DllImport("dwmapi.dll")]static extern int DwmSetWindowAttribute(IntPtr hwnd,int attribute,ref int value,int size);
 [DllImport("user32.dll")]static extern IntPtr GetWindowDpiAwarenessContext(IntPtr hwnd);
 [DllImport("user32.dll")]static extern bool AreDpiAwarenessContextsEqual(IntPtr a,IntPtr b);
 [DllImport("user32.dll")]static extern uint GetDpiForWindow(IntPtr hwnd);
}
}
