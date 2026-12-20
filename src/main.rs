use eframe::egui::{self, Color32, FontData, FontFamily, FontId, Pos2, Rect, RichText, Stroke, Vec2};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const BG: Color32 = Color32::from_rgb(13, 16, 23);
const PANEL: Color32 = Color32::from_rgb(22, 27, 37);
const PANEL2: Color32 = Color32::from_rgb(29, 35, 48);
const TEXT: Color32 = Color32::from_rgb(235, 241, 250);
const MUTED: Color32 = Color32::from_rgb(142, 155, 176);
const CYAN: Color32 = Color32::from_rgb(43, 218, 221);
const PURPLE: Color32 = Color32::from_rgb(156, 105, 255);
const ORANGE: Color32 = Color32::from_rgb(255, 148, 62);
const GREEN: Color32 = Color32::from_rgb(70, 220, 155);
const BANDS: [(&str, f32); 10] = [("31 Гц",31.),("62 Гц",62.),("125 Гц",125.),("250 Гц",250.),("500 Гц",500.),("1 кГц",1000.),("2 кГц",2000.),("4 кГц",4000.),("8 кГц",8000.),("16 кГц",16000.)];

#[derive(Clone)] struct Device { name: String, description: String }
#[derive(Clone, Copy, PartialEq)] enum Workspace { Output, Mic, Studio }
#[derive(Clone, Copy, PartialEq)] enum MicMode { Studio, Radio, Low, High, Robot, Echo }
#[derive(Clone, Copy, PartialEq)] enum Preset { Flat, Bass, Cinema, Game, Crystal, Voice }
struct App {
    tab: Workspace, sinks: Vec<Device>, sources: Vec<Device>, sink_idx: usize, source_idx: usize,
    bands: [f32;10], preset: Preset, bass: f32, width: f32, limiter: f32, volume: f32, input_gain: f32,
    output_on: bool, mic_on: bool, mic_monitor: bool, mic_mode: MicMode,
    output_child: Option<Child>, mic_child: Option<Child>, monitor_child: Option<Child>, recorder: Option<Child>,
    recorder_started: Option<Instant>, paused: bool, paused_since: Option<Instant>, paused_total: Duration, recorder_path: String, record_system: bool,
    imported: Option<PathBuf>, processed: Option<PathBuf>, last_recording: Option<PathBuf>, import_status: String, toast: String, toast_until: Instant,
    update_ready: Arc<Mutex<bool>>, update_finished: Arc<Mutex<bool>>, update_repo: Option<PathBuf>, updating: bool, update_error: Arc<Mutex<String>>, meter_level: Arc<Mutex<f32>>, meter_history: Arc<Mutex<Vec<f32>>>, last_refresh: Instant,
}
impl Default for App {
    fn default() -> Self {
        let (sinks,sources) = get_devices();
        Self { tab:Workspace::Output,sinks,sources,sink_idx:0,source_idx:0,bands:[0.;10],preset:Preset::Flat,bass:0.,width:0.,limiter:0.,volume:100.,input_gain:100.,output_on:false,mic_on:false,mic_monitor:false,mic_mode:MicMode::Studio,output_child:None,mic_child:None,monitor_child:None,recorder:None,recorder_started:None,paused:false,paused_since:None,paused_total:Duration::ZERO,recorder_path:String::new(),record_system:false,imported:None,processed:None,last_recording:None,import_status:String::new(),toast:String::new(),toast_until:Instant::now(),update_ready:Arc::new(Mutex::new(false)),update_finished:Arc::new(Mutex::new(false)),update_repo:find_update_repo(),updating:false,update_error:Arc::new(Mutex::new(String::new())),meter_level:Arc::new(Mutex::new(0.0)),meter_history:Arc::new(Mutex::new(Vec::new())),last_refresh:Instant::now()-Duration::from_secs(30) }
    }
}
impl App {
    fn notify(&mut self, text: impl Into<String>) { self.toast=text.into(); self.toast_until=Instant::now()+Duration::from_secs(4); }
    fn sink(&self)->String { self.sinks.get(self.sink_idx).map(|d|d.name.clone()).unwrap_or_else(||"@DEFAULT_SINK@".into()) }
    fn source(&self)->String { self.sources.get(self.source_idx).map(|d|d.name.clone()).unwrap_or_else(||"@DEFAULT_SOURCE@".into()) }
    fn filters(&self)->String {
        let mut f=Vec::new();
        for (i,(_,hz)) in BANDS.iter().enumerate(){ if self.bands[i].abs()>0.05 { f.push(format!("equalizer=f={hz}:width_type=o:width=1:g={:0.2}",self.bands[i])); } }
        if self.bass>0.05 { f.push(format!("bass=g={:0.1}:f=90:w=0.6",self.bass*8.)); }
        if self.width>0.05 { f.push(format!("extrastereo=m={:0.2}:c=0.8",1.0+self.width*1.5)); }
        if self.limiter>0.05 { f.push(format!("alimiter=limit={:0.3}:level=disabled",1.0-self.limiter*0.48)); }
        f.join(",")
    }
    fn preset(&mut self,p:Preset){ self.preset=p; self.bands=[0.;10]; self.bass=0.;self.width=0.;self.limiter=0.15;
        match p { Preset::Bass=>{self.bands=[5.,4.,3.,1.,0.,0.,0.,0.,0.,0.];self.bass=0.75;},Preset::Cinema=>{self.bands=[1.,1.,0.,-1.,-1.,0.,1.,2.,2.,1.];self.width=0.85;self.limiter=0.22;},Preset::Game=>{self.bands=[-2.,-1.,0.,1.,2.,3.,4.,4.,2.,0.];self.width=0.25;self.limiter=0.3;},Preset::Crystal=>{self.bands=[1.,1.,0.,0.,-1.,0.,1.,2.,3.,2.];self.width=0.25;},Preset::Voice=>{self.bands=[-2.,-1.,0.,1.,2.,3.,3.,2.,0.,-1.];self.bass=0.1;},Preset::Flat=>{self.limiter=0.;} }
        if self.output_on { self.restart_output(); }
    }
    fn cleanup_dead(&mut self){ for c in [&mut self.output_child,&mut self.mic_child,&mut self.monitor_child,&mut self.recorder].into_iter().flatten(){ let _=c.try_wait(); } }
    fn restart_output(&mut self){ self.stop_output(); if self.output_on { if let Err(e)=self.start_output(){self.output_on=false;self.stop_output();self.notify(format!("Не удалось включить обработку: {e}"));} } }
    fn start_output(&mut self)->Result<(),String>{
        ensure_null_sink("nexorafx_output")?;
        run("pactl", &["set-default-sink","nexorafx_output"])?;
        move_sink_inputs("nexorafx_output");
        let input="nexorafx_output.monitor";
        let out=self.sink();
        let filters=with_meter(&self.filters());
        let mut args=vec!["-hide_banner","-loglevel","info","-nostats","-f","pulse","-i",input.as_str(),"-af",filters.as_str(),"-f","pulse",out.as_str()];
        self.output_child=Some(spawn_meter("ffmpeg",&args,self.meter_level.clone(),self.meter_history.clone())?); Ok(())
    }
    fn stop_output(&mut self){kill(&mut self.output_child);let sink=self.sink();let _=run("pactl", &["set-default-sink",sink.as_str()]);move_sink_inputs(&sink);if let Ok(mut v)=self.meter_level.lock(){*v=0.0;}}
    fn start_mic(&mut self)->Result<(),String>{
        ensure_null_sink("nexorafx_mic")?;
        let source=self.source(); let filters=with_meter(&mic_filters(self.mic_mode,&self.filters()));
        let args=["-hide_banner","-loglevel","info","-f","pulse","-i",source.as_str(),"-af",filters.as_str(),"-f","pulse","nexorafx_mic"];
        self.mic_child=Some(spawn_meter("ffmpeg",&args,self.meter_level.clone(),self.meter_history.clone())?);
        if self.mic_monitor { self.start_monitor()?; } Ok(())
    }
    fn start_monitor(&mut self)->Result<(),String>{
        let out=self.sink();let args=["-hide_banner","-loglevel","error","-f","pulse","-i","nexorafx_mic.monitor","-f","pulse",out.as_str()];
        self.monitor_child=Some(spawn("ffmpeg",&args)?);Ok(())
    }
    fn toggle_mic(&mut self){if self.mic_on{self.stop_mic();}else{match self.start_mic(){Ok(())=>self.mic_on=true,Err(e)=>{self.stop_mic();self.notify(format!("Микрофон: {e}"))}}}}
    fn stop_mic(&mut self){kill(&mut self.mic_child);kill(&mut self.monitor_child);self.mic_on=false;if let Ok(mut v)=self.meter_level.lock(){*v=0.0;}}
    fn start_recording(&mut self){
        if self.recorder.is_some(){return}
        let base=PathBuf::from(std::env::var("HOME").unwrap_or_else(|_|".".into())).join("Nexora/Media/Audio");
        if let Err(e)=std::fs::create_dir_all(&base){self.notify(format!("Не удалось создать папку записи: {e}"));return;}
        let chosen=if self.recorder_path.trim().is_empty(){"wav".to_string()}else{self.recorder_path.trim().trim_start_matches('.').to_lowercase()};
        let ext=if ["wav","mp3","flac"].contains(&chosen.as_str()){chosen.as_str()}else{"wav"};
        let path=base.join(format!("Запись_{}.{}",chrono_free_timestamp(),ext));
        self.last_recording=Some(path.clone());
        let input=if self.record_system {"@DEFAULT_SINK@.monitor".to_string()} else {self.source()};
        let filters=if self.record_system{self.filters()}else{mic_filters(self.mic_mode,&self.filters())};
        let filters=with_meter(&filters);
        let mut args=vec!["-y","-hide_banner","-loglevel","info","-f","pulse","-i",input.as_str(),"-af",filters.as_str()];
        match ext {"mp3"=>args.extend(["-codec:a","libmp3lame","-q:a","2"]),"flac"=>args.extend(["-codec:a","flac"]),_=>args.extend(["-codec:a","pcm_s16le"]) }
        args.push(path.to_str().unwrap_or("recording.wav"));
        match spawn_meter("ffmpeg",&args,self.meter_level.clone(),self.meter_history.clone()){Ok(c)=>{self.recorder=Some(c);self.recorder_started=Some(Instant::now());self.paused=false;self.paused_since=None;self.paused_total=Duration::ZERO;self.notify("Запись началась");},Err(e)=>self.notify(format!("Не удалось начать запись: {e}"))}
    }
    fn pause_recording(&mut self){if let Some(c)=self.recorder.as_mut(){unsafe{libc::kill(c.id() as i32,if self.paused{libc::SIGCONT}else{libc::SIGSTOP});}if self.paused{if let Some(since)=self.paused_since.take(){self.paused_total+=since.elapsed();}}else{self.paused_since=Some(Instant::now());}self.paused=!self.paused;}}
    fn stop_recording(&mut self){if self.paused{if let Some(c)=self.recorder.as_mut(){unsafe{libc::kill(c.id() as i32,libc::SIGCONT);}}}kill(&mut self.recorder);self.recorder_started=None;self.paused=false;self.paused_since=None;self.paused_total=Duration::ZERO;self.notify("Запись сохранена в Nexora/Media/Audio");}
    fn process_import(&mut self,kind:&str){
        let Some(path)=self.imported.clone().or_else(||self.last_recording.clone()) else{self.notify("Сначала выберите файл или сделайте запись");return};
        let mut filters=match kind {"тишина"=>"silenceremove=start_periods=1:start_threshold=-45dB:start_silence=0.15:stop_periods=-1:stop_threshold=-45dB:stop_silence=0.25".to_string(),"бас"=>"bass=g=8:f=90:w=0.6,alimiter=limit=0.92:level=disabled".to_string(),_=>"afftdn=nf=-25,acompressor=threshold=0.12:ratio=3:attack=15:release=180,alimiter=limit=0.92:level=disabled".to_string()};
        if kind=="вокал" && !self.filters().is_empty(){filters=format!("{},{}",self.filters(),filters);}
        let target=path.with_file_name(format!("{}_Nexora.wav",path.file_stem().unwrap_or_default().to_string_lossy()));
        let args=["-y","-hide_banner","-loglevel","error","-i",path.to_str().unwrap_or(""),"-af",filters.as_str(),"-c:a","pcm_s16le",target.to_str().unwrap_or("")];
        match Command::new("ffmpeg").args(args).status(){Ok(s) if s.success()=>{self.processed=Some(target.clone());self.import_status=format!("Обработанный файл: {}",target.display());self.notify("Обработка завершена");},Ok(_)=>self.import_status="Ошибка ffmpeg при обработке файла".into(),Err(e)=>self.import_status=format!("Не удалось запустить ffmpeg: {e}")}
    }
    fn check_update(&mut self){let Some(root)=self.update_repo.clone() else{return};let ready=self.update_ready.clone();std::thread::spawn(move||{let _=Command::new("git").args(["fetch","origin"]).current_dir(&root).stdout(Stdio::null()).stderr(Stdio::null()).status();let ahead=Command::new("git").args(["rev-list","--count","HEAD..@{u}"]).current_dir(&root).output().ok().filter(|o|o.status.success()).map(|o|String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().unwrap_or(0)>0).unwrap_or(false);if let Ok(mut r)=ready.lock(){*r=ahead;}});}
    fn do_update(&mut self){let Some(root)=self.update_repo.clone() else{self.notify("Не найден исходный каталог для обновления");return};self.updating=true;if let Ok(mut done)=self.update_finished.lock(){*done=false;}let err=self.update_error.clone();let finished=self.update_finished.clone();std::thread::spawn(move||{let result=(||->Result<(),String>{run_at(&root,"git", &["pull","--ff-only"])?;run_at(&root,"cargo", &["build","--release"])?;let bin=root.join("target/release/nexora-fx");let dest=PathBuf::from(std::env::var("HOME").unwrap_or_else(|_|".".into())).join("Nexora/Bin/nexora-fx");std::fs::create_dir_all(dest.parent().unwrap()).map_err(|e|e.to_string())?;std::fs::copy(bin,&dest).map_err(|e|e.to_string())?;Command::new(&dest).spawn().map_err(|e|e.to_string())?;Ok(())})();if let Err(e)=result{if let Ok(mut x)=err.lock(){*x=e;}}if let Ok(mut done)=finished.lock(){*done=true;}});}
}
impl Drop for App {fn drop(&mut self){if self.output_on{self.stop_output();}else{kill(&mut self.output_child);}self.stop_mic();self.stop_recording();}}
impl eframe::App for App {
 fn update(&mut self,ctx:&egui::Context,_:&mut eframe::Frame){
    self.cleanup_dead();if self.updating&&*self.update_finished.lock().unwrap_or_else(|e|e.into_inner()){self.updating=false;let e=self.update_error.lock().unwrap_or_else(|x|x.into_inner()).clone();if e.is_empty(){self.notify("Обновление собрано; перезапускаю приложение");ctx.send_viewport_cmd(egui::ViewportCommand::Close);}else{self.notify(format!("Ошибка обновления: {e}"));}} if self.last_refresh.elapsed()>Duration::from_secs(15){self.last_refresh=Instant::now();self.check_update();} ctx.request_repaint_after(Duration::from_millis(90));
    egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::same(26))).show(ctx,|ui|{
        header(ui,self);
        ui.add_space(24.);
        ui.horizontal(|ui|{tab(ui,&mut self.tab,Workspace::Output,"SPEAKER_HIGH","Выход","Наушники и колонки");tab(ui,&mut self.tab,Workspace::Mic,"MICROPHONE","Микрофон","Чистый голос и эффекты");tab(ui,&mut self.tab,Workspace::Studio,"RECORD","Студия звукозаписи","Запись и обработка");});
        ui.add_space(20.);
        match self.tab {Workspace::Output=>self.output_ui(ui),Workspace::Mic=>self.mic_ui(ui),Workspace::Studio=>self.studio_ui(ui)}
        if Instant::now()<self.toast_until {ui.add_space(10.);ui.label(RichText::new(&self.toast).color(CYAN).size(14.));}
    });
 }
}
impl App {
 fn output_ui(&mut self,ui:&mut egui::Ui){
    ui.horizontal(|ui|{
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width()*0.58,ui.available_height()),egui::Layout::top_down(egui::Align::Min),|ui|{
            section(ui,"УСТРОЙСТВО ВЫВОДА");if device_combo(ui,"Устройство воспроизведения",&self.sinks,&mut self.sink_idx){let _=run("pactl", &["set-sink-volume",self.sink().as_str(),&format!("{:.0}%",self.volume)]);if self.output_on{self.restart_output();}}
            ui.add_space(12.);let old_volume=self.volume;slider_card(ui,"Основная громкость",&mut self.volume,0.0..=150.0," %");if (old_volume-self.volume).abs()>0.1{let _=run("pactl", &["set-sink-volume",self.sink().as_str(),&format!("{:.0}%",self.volume)]);}
            ui.add_space(12.);section(ui,"ПРОФИЛЬ ЗВУКА");
            for (p,title,sub) in [(Preset::Bass,"Мощный бас","Насыщенный низ"),(Preset::Cinema,"Кинотеатр 3D","Широкая сцена"),(Preset::Game,"Игровой режим","Чётче слышны шаги"),(Preset::Crystal,"Кристальная музыка","Детальный Hi-Fi"),(Preset::Voice,"Чёткий голос","Речь и подкасты")] {if preset_button(ui,self.preset,p,title,sub){self.preset(p);}}
            ui.add_space(12.);section(ui,"ПАРАМЕТРИЧЕСКИЙ ЭКВАЛАЙЗЕР");
            let old_bands=self.bands;ui.horizontal_wrapped(|ui|for(i,(label,_))in BANDS.iter().enumerate(){ui.vertical(|ui|{ui.label(RichText::new(format!("{:0.0}",self.bands[i])).color(CYAN).size(11.));ui.add(egui::Slider::new(&mut self.bands[i],-12.0..=12.0).vertical().show_value(false).custom_formatter(|v,_|format!("{v:0.0} дБ")));ui.label(RichText::new(*label).size(10.).color(MUTED));});});if self.bands!=old_bands&&self.output_on{self.restart_output();}
            ui.add_space(10.);let old_controls=(self.bass,self.width,self.limiter);ui.horizontal(|ui|{compact_slider(ui,"Усиление баса",&mut self.bass);compact_slider(ui,"Ширина стерео",&mut self.width);compact_slider(ui,"Ограничитель",&mut self.limiter);});if old_controls!=(self.bass,self.width,self.limiter)&&self.output_on{self.restart_output();}
        });
        ui.add_space(14.);
        ui.vertical(|ui|{ui.set_min_width(260.);section(ui,"ОБРАБОТКА ВЫХОДА");card(ui,|ui|{ui.label(RichText::new("Маршрутизация через NexoraFX").color(TEXT).strong());ui.add_space(5.);ui.label(RichText::new("Приложения выводят звук в виртуальный выход NexoraFX, а фильтры передают его на выбранное устройство.").color(MUTED).size(12.));ui.add_space(12.);let label=if self.output_on{"Обработка включена"}else{"Включить обработку"};if big_button(ui,label,self.output_on){self.output_on=!self.output_on;if self.output_on{match self.start_output(){Ok(())=>self.notify("Выход NexoraFX включён"),Err(e)=>{self.output_on=false;self.stop_output();self.notify(e)}}}else{self.stop_output();self.notify("Обработка выхода выключена");}}});
            ui.add_space(14.);section(ui,"УРОВЕНЬ АУДИОСИГНАЛА");card(ui,|ui|{let (rect,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),160.),egui::Sense::hover());draw_spectrum(ui.painter(),rect,*self.meter_level.lock().unwrap_or_else(|e|e.into_inner()));ui.label(RichText::new(if self.output_on{"Амплитуда сигнала по статистике FFmpeg"}else{"Включите обработку для маршрутизации аудио"}).color(MUTED).size(11.));});
            ui.add_space(14.);section(ui,"СОСТОЯНИЕ");status_card(ui,if self.output_on{"Цепочка фильтров активна"}else{"Ожидание аудиоустройства"},self.output_on);
        });
    });
 }
 fn mic_ui(&mut self,ui:&mut egui::Ui){ui.horizontal(|ui|{
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width()*0.58,ui.available_height()),egui::Layout::top_down(egui::Align::Min),|ui|{section(ui,"УСТРОЙСТВО ВВОДА");if device_combo(ui,"Микрофон",&self.sources,&mut self.source_idx){let _=run("pactl", &["set-source-volume",self.source().as_str(),&format!("{:.0}%",self.input_gain)]);if self.mic_on{self.stop_mic();self.toggle_mic();}}ui.add_space(12.);let old_gain=self.input_gain;slider_card(ui,"Уровень входа",&mut self.input_gain,0.0..=150.0," %");if (old_gain-self.input_gain).abs()>0.1{let _=run("pactl", &["set-source-volume",self.source().as_str(),&format!("{:.0}%",self.input_gain)]);}ui.add_space(12.);section(ui,"РЕЖИМ МИКРОФОНА");
    for (mode,title,desc) in [(MicMode::Studio,"Студийный голос","Шумоподавление, компрессор, деэссер и тёплая подача"),(MicMode::Radio,"Радиоведущий","Глубокий тембр и ограничитель пиков"),(MicMode::Low,"Низкий голос","Сдвиг тона вниз"),(MicMode::High,"Высокий голос","Сдвиг тона вверх"),(MicMode::Robot,"Робот","Кольцевая модуляция"),(MicMode::Echo,"Эхо и реверберация","Задержка и хвост реверберации")] {if mode_button(ui,&mut self.mic_mode,mode,title,desc){if self.mic_on{self.stop_mic();self.toggle_mic();}}}
    });ui.add_space(14.);ui.vertical(|ui|{ui.set_min_width(260.);section(ui,"ЖИВОЙ ВХОД");card(ui,|ui|{ui.label(RichText::new("Микрофонный сигнал").color(TEXT).strong());ui.add_space(10.);let (r,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),18.),egui::Sense::hover());meter(ui.painter(),r,*self.meter_level.lock().unwrap_or_else(|e|e.into_inner()));ui.add_space(7.);ui.label(RichText::new(if self.mic_on{"Уровень контролируется аудиодвижком"}else{"Включите цепочку обработки"}).color(MUTED).size(11.));});ui.add_space(12.);if big_button(ui,if self.mic_on{"Остановить обработку микрофона"}else{"Включить обработку микрофона"},self.mic_on){self.toggle_mic();}ui.add_space(8.);let mut monitor=self.mic_monitor;if ui.checkbox(&mut monitor,"Прослушивать обработанный микрофон").changed(){self.mic_monitor=monitor;if self.mic_on{if monitor{if let Err(e)=self.start_monitor(){self.notify(e)}}else{kill(&mut self.monitor_child);}}}ui.add_space(10.);status_card(ui,if self.mic_on{"Микрофон обрабатывается в реальном времени"}else{"Микрофон не обрабатывается"},self.mic_on);});});}
 fn studio_ui(&mut self,ui:&mut egui::Ui){ui.columns(2,|cols|{
    let ui=&mut cols[0];section(ui,"ЗАПИСЬ ГОЛОСА");card(ui,|ui|{ui.horizontal(|ui|{ui.label(RichText::new("Источник").color(MUTED));ui.radio_value(&mut self.record_system,false,"Микрофон");ui.radio_value(&mut self.record_system,true,"Системный звук");});ui.add_space(7.);ui.label(RichText::new("Формат записи").color(MUTED));egui::ComboBox::from_id_salt("recformat").selected_text(if self.recorder_path.is_empty(){"WAV"}else{&self.recorder_path}).show_ui(ui,|ui|{ui.selectable_value(&mut self.recorder_path,"wav".into(),"WAV");ui.selectable_value(&mut self.recorder_path,"mp3".into(),"MP3");ui.selectable_value(&mut self.recorder_path,"flac".into(),"FLAC");});ui.add_space(10.);let seconds=self.recorder_started.map(|t|{let paused_now=self.paused_since.map(|since|since.elapsed()).unwrap_or_default();t.elapsed().saturating_sub(self.paused_total).saturating_sub(paused_now).as_secs_f32()}).unwrap_or(0.);ui.horizontal(|ui|{ui.label(RichText::new(format_time(seconds)).size(26.).monospace().color(if self.recorder.is_some(){ORANGE}else{TEXT}));ui.label(RichText::new(if self.paused{"ПАУЗА"}else if self.recorder.is_some(){"ИДЁТ ЗАПИСЬ"}else{"ГОТОВО К ЗАПИСИ"}).size(11.).color(MUTED));});let (r,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),75.),egui::Sense::hover());let history=self.meter_history.lock().unwrap_or_else(|e|e.into_inner()).clone();draw_wave(ui.painter(),r,&history);ui.add_space(7.);ui.horizontal(|ui|{if self.recorder.is_none(){let label=format!("{} Начать запись",egui_phosphor::regular::RECORD);if big_button(ui,&label,false){self.start_recording();}}else{if button(ui,if self.paused{"Продолжить"}else{"Пауза"},CYAN){self.pause_recording();}if button(ui,"Остановить",ORANGE){self.stop_recording();}}});ui.add_space(7.);ui.label(RichText::new("Файлы сохраняются в ~/Nexora/Media/Audio").color(MUTED).size(11.));});
    ui.add_space(16.);section(ui,"БЫСТРЫЕ ФИЛЬТРЫ");ui.horizontal_wrapped(|ui|{if button(ui,"Авто-вырезка тишины",PURPLE){self.process_import("тишина");}if button(ui,"Очистить голос",CYAN){self.process_import("вокал");}if button(ui,"Усилить бас",ORANGE){self.process_import("бас");}});
    let ui=&mut cols[1];section(ui,"ОБРАБОТКА ФАЙЛА");card(ui,|ui|{ui.label(RichText::new("Импорт аудио или видео для извлечения и обработки звука").color(MUTED).size(12.));ui.add_space(12.);if button(ui,"Выбрать файл",PURPLE){if let Some(path)=rfd::FileDialog::new().add_filter("Аудио и видео",&["wav","mp3","flac","ogg","m4a","mp4","mkv","webm","mov"]).pick_file(){self.imported=Some(path);self.processed=None;self.import_status.clear();}}ui.add_space(9.);ui.label(RichText::new(self.imported.as_ref().map(|p|p.display().to_string()).unwrap_or_else(||"Файл не выбран".into())).color(TEXT).size(12.));if !self.import_status.is_empty(){ui.add_space(6.);ui.label(RichText::new(&self.import_status).color(CYAN).size(11.));}});
    ui.add_space(16.);section(ui,"ЭКОСИСТЕМА NEXORA");card(ui,|ui|{ui.label(RichText::new("Передать обработанную запись в NexoraStudio").color(MUTED).size(12.));ui.add_space(10.);if button(ui,"Отправить в NexoraStudio",CYAN){let maybe=self.imported.clone();if let Some(p)=self.processed.clone().or(maybe){self.open_studio_file(&p);}else{self.open_studio_latest();}}});
 });}
 fn open_studio_file(&mut self,path:&Path){match Command::new("nexora-studio").arg(path).spawn(){Ok(_)=>self.notify("Файл открыт в NexoraStudio"),Err(_)=>self.notify("Не найдено приложение nexora-studio")}}
 fn open_studio_latest(&mut self){let base=PathBuf::from(std::env::var("HOME").unwrap_or_else(|_|".".into())).join("Nexora/Media/Audio");let file=std::fs::read_dir(base).ok().and_then(|it|it.flatten().filter_map(|e|{let m=e.metadata().ok()?;Some((m.modified().ok()?,e.path()))}).max_by_key(|x|x.0).map(|x|x.1));if let Some(p)=file{self.open_studio_file(&p)}else{self.notify("Сначала запишите или выберите аудиофайл")}}
}
fn header(ui:&mut egui::Ui,app:&mut App){ui.horizontal(|ui|{ui.vertical(|ui|{ui.horizontal(|ui|{ui.label(RichText::new("NEXORA").size(28.).strong().color(TEXT));ui.label(RichText::new("FX").size(28.).strong().color(CYAN));});ui.label(RichText::new("АУДИОСТУДИЯ РЕАЛЬНОГО ВРЕМЕНИ").size(10.).color(MUTED));});ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{let ready=*app.update_ready.lock().unwrap_or_else(|e|e.into_inner());if ready{let label=if app.updating{format!("{} Обновление…",egui_phosphor::regular::ARROW_CLOCKWISE)}else{format!("{} Обновить NexoraFX",egui_phosphor::regular::FIRE)};if button(ui,&label,ORANGE)&&!app.updating{app.do_update();}}else{ui.label(RichText::new("АУДИОСИСТЕМА ГОТОВА").size(10.).color(GREEN));}ui.add_space(12.);});});}
fn tab(ui:&mut egui::Ui,current:&mut Workspace,id:&str,icon:&str,title:&str,sub:&str){let selected=*current==match title{"Выход"=>Workspace::Output,"Микрофон"=>Workspace::Mic,_=>Workspace::Studio};let (rect,response)=ui.allocate_exact_size(Vec2::new((ui.available_width()-24.)/3.,62.),egui::Sense::click());let fill=if selected{PANEL2}else{PANEL};ui.painter().rect_filled(rect,10.,fill);if selected{ui.painter().line_segment([Pos2::new(rect.left()+12.,rect.bottom()-2.),Pos2::new(rect.right()-12.,rect.bottom()-2.)],Stroke::new(2.,CYAN));}let c=if selected{CYAN}else{MUTED};paint_icon(ui.painter(),Pos2::new(rect.left()+22.,rect.center().y),icon,c);ui.painter().text(Pos2::new(rect.left()+42.,rect.center().y-8.),egui::Align2::LEFT_CENTER,title,FontId::proportional(14.),if selected{TEXT}else{MUTED});ui.painter().text(Pos2::new(rect.left()+42.,rect.center().y+12.),egui::Align2::LEFT_CENTER,sub,FontId::proportional(10.),MUTED);if response.clicked(){*current=match title{"Выход"=>Workspace::Output,"Микрофон"=>Workspace::Mic,_=>Workspace::Studio};}let _=id;}
fn section(ui:&mut egui::Ui,label:&str){ui.label(RichText::new(label).size(10.).strong().color(MUTED));ui.add_space(7.);}
fn card(ui:&mut egui::Ui,add:impl FnOnce(&mut egui::Ui)){egui::Frame::new().fill(PANEL).corner_radius(10).inner_margin(14.).show(ui,add);}
fn device_combo(ui:&mut egui::Ui,label:&str,devices:&[Device],selected:&mut usize)->bool{ui.label(RichText::new(label).color(MUTED).size(11.));let before=*selected;egui::ComboBox::from_id_salt(label).width(ui.available_width()).selected_text(devices.get(*selected).map(|d|d.description.clone()).unwrap_or_else(||"Устройство не найдено".into())).show_ui(ui,|ui|{for(i,d)in devices.iter().enumerate(){ui.selectable_value(selected,i,&d.description);}});before!=*selected}
fn slider_card(ui:&mut egui::Ui,label:&str,value:&mut f32,range:std::ops::RangeInclusive<f32>,suffix:&str){card(ui,|ui|{ui.horizontal(|ui|{ui.label(RichText::new(label).color(TEXT));ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|ui.label(RichText::new(format!("{:0.0}{suffix}",*value)).color(CYAN).strong()));});ui.add(egui::Slider::new(value,range).show_value(false));});}
fn compact_slider(ui:&mut egui::Ui,label:&str,value:&mut f32){ui.vertical(|ui|{ui.label(RichText::new(label).size(10.).color(MUTED));ui.add(egui::Slider::new(value,0.0..=1.0).show_value(false));});}
fn preset_button(ui:&mut egui::Ui,current:Preset,p:Preset,title:&str,sub:&str)->bool{let selected=current==p;let(r,response)=ui.allocate_exact_size(Vec2::new(ui.available_width(),43.),egui::Sense::click());ui.painter().rect_filled(r,8.0,if selected{PANEL2}else{PANEL});ui.painter().circle_filled(Pos2::new(r.left()+15.,r.center().y),4.,if selected{CYAN}else{MUTED});ui.painter().text(Pos2::new(r.left()+29.,r.center().y-6.),egui::Align2::LEFT_CENTER,title,FontId::proportional(12.),TEXT);ui.painter().text(Pos2::new(r.right()-10.,r.center().y+7.),egui::Align2::RIGHT_CENTER,sub,FontId::proportional(9.),MUTED);response.clicked()}
fn mode_button(ui:&mut egui::Ui,current:&mut MicMode,m:MicMode,title:&str,desc:&str)->bool{let selected=*current==m;let(r,response)=ui.allocate_exact_size(Vec2::new(ui.available_width(),47.),egui::Sense::click());ui.painter().rect_filled(r,8.0,if selected{PANEL2}else{PANEL});ui.painter().circle_filled(Pos2::new(r.left()+14.,r.center().y),4.,if selected{PURPLE}else{MUTED});ui.painter().text(Pos2::new(r.left()+28.,r.center().y-6.),egui::Align2::LEFT_CENTER,title,FontId::proportional(12.),TEXT);ui.painter().text(Pos2::new(r.left()+28.,r.center().y+10.),egui::Align2::LEFT_CENTER,desc,FontId::proportional(9.),MUTED);if response.clicked(){*current=m;true}else{false}}
fn big_button(ui:&mut egui::Ui,label:&str,active:bool)->bool{let(r,response)=ui.allocate_exact_size(Vec2::new(ui.available_width(),42.),egui::Sense::click());ui.painter().rect_filled(r,9.,if active{Color32::from_rgb(37,72,76)}else{Color32::from_rgb(28,112,117)});ui.painter().text(r.center(),egui::Align2::CENTER_CENTER,label,FontId::proportional(13.),TEXT);response.clicked()}
fn button(ui:&mut egui::Ui,label:&str,color:Color32)->bool{let resp=ui.add(egui::Button::new(RichText::new(label).color(TEXT)).fill(color.gamma_multiply(0.58)).stroke(Stroke::new(1.,color)).corner_radius(8));resp.clicked()}
fn status_card(ui:&mut egui::Ui,label:&str,active:bool){card(ui,|ui|{ui.horizontal(|ui|{ui.painter().circle_filled(ui.cursor().min+Vec2::new(4.,8.),4.,if active{GREEN}else{MUTED});ui.add_space(13.);ui.label(RichText::new(label).color(TEXT).size(11.));});});}
fn meter(p:&egui::Painter,r:Rect,level:f32){p.rect_filled(r,6.,PANEL2);let w=r.width()*level.clamp(0.,1.);p.rect_filled(Rect::from_min_size(r.min,Vec2::new(w,r.height())),6.,if level>0.82{ORANGE}else{CYAN});}
fn draw_spectrum(p:&egui::Painter,r:Rect,level:f32){p.rect_filled(r,8.,Color32::from_rgb(16,21,30));let n=36;let h=(r.height()*level.clamp(0.0,1.0)).max(1.0);for i in 0..n{let x=r.left()+r.width()*(i as f32+0.5)/n as f32;p.rect_filled(Rect::from_min_max(Pos2::new(x-2.0,r.bottom()-h),Pos2::new(x+2.0,r.bottom())),2.0,if i%4==0{PURPLE}else{CYAN});}}
fn draw_wave(p:&egui::Painter,r:Rect,history:&[f32]){p.rect_filled(r,8.,Color32::from_rgb(16,21,30));p.line_segment([Pos2::new(r.left(),r.center().y),Pos2::new(r.right(),r.center().y)],Stroke::new(1.0,PANEL2));if history.len()<2{return}let start=history.len().saturating_sub(150);let data=&history[start..];let pts:Vec<Pos2>=data.iter().enumerate().map(|(i,v)|{let x=r.left()+r.width()*i as f32/(data.len()-1) as f32;let y=r.bottom()-v.clamp(0.0,1.0)*r.height();Pos2::new(x,y)}).collect();p.add(egui::Shape::line(pts,Stroke::new(1.6,CYAN)));}
fn paint_icon(p:&egui::Painter,pos:Pos2,name:&str,color:Color32){let glyph=match name{"SPEAKER_HIGH"=>egui_phosphor::regular::SPEAKER_HIGH,"MICROPHONE"=>egui_phosphor::regular::MICROPHONE,_=>egui_phosphor::regular::RECORD};p.text(pos,egui::Align2::CENTER_CENTER,glyph,FontId::proportional(19.),color);}
fn get_devices()->(Vec<Device>,Vec<Device>){(devices("sinks"),devices("sources"))}
fn devices(kind:&str)->Vec<Device>{let output=Command::new("pactl").args(["list",kind,"short"]).output().ok();output.map(|o|String::from_utf8_lossy(&o.stdout).lines().filter_map(|l|{let mut p=l.split_whitespace();let _index=p.next()?;let name=p.next()?.to_string();if name.ends_with(".monitor")||name.starts_with("nexorafx_"){return None}let desc=name.replace(&['.','_'][..]," ");Some(Device{name,description:desc})}).collect()).unwrap_or_default()}
fn run_at(dir:&Path,cmd:&str,args:&[&str])->Result<(),String>{let out=Command::new(cmd).args(args).current_dir(dir).output().map_err(|e|format!("{cmd}: {e}"))?;if out.status.success(){Ok(())}else{Err(String::from_utf8_lossy(&out.stderr).trim().to_string())}}
fn run(cmd:&str,args:&[&str])->Result<(),String>{let out=Command::new(cmd).args(args).output().map_err(|e|format!("{cmd}: {e}"))?;if out.status.success(){Ok(())}else{Err(String::from_utf8_lossy(&out.stderr).trim().to_string())}}
fn move_sink_inputs(target:&str){if let Ok(out)=Command::new("pactl").args(["list","short","sink-inputs"]).output(){for line in String::from_utf8_lossy(&out.stdout).lines(){if let Some(id)=line.split_whitespace().next(){let _=run("pactl", &["move-sink-input",id,target]);}}}}
fn find_update_repo()->Option<PathBuf>{let mut candidates=Vec::new();if let Ok(v)=std::env::var("NEXORAFX_SOURCE"){candidates.push(PathBuf::from(v));}if let Ok(v)=std::env::current_dir(){candidates.push(v);}candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));if let Ok(home)=std::env::var("HOME"){candidates.push(PathBuf::from(home).join("Nexora/Source/NexoraFX"));}candidates.into_iter().find(|p|p.join(".git").exists())}
fn with_meter(filters:&str)->String{if filters.is_empty(){"astats=metadata=1:reset=1,ametadata=print:key=lavfi.astats.Overall.RMS_level".into()}else{format!("{filters},astats=metadata=1:reset=1,ametadata=print:key=lavfi.astats.Overall.RMS_level")}}
fn spawn_meter(cmd:&str,args:&[&str],level:Arc<Mutex<f32>>,history:Arc<Mutex<Vec<f32>>>)->Result<Child,String>{let mut child=Command::new(cmd).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e|format!("{cmd}: {e}"))?;if let Some(stderr)=child.stderr.take(){std::thread::spawn(move||{use std::io::BufRead;for line in std::io::BufReader::new(stderr).lines().flatten(){if let Some(raw)=line.split("lavfi.astats.Overall.RMS_level=").nth(1){if let Ok(db)=raw.trim().parse::<f32>(){let value=if db.is_finite(){((db+60.0)/60.0).clamp(0.0,1.0)}else{0.0};if let Ok(mut v)=level.lock(){*v=value;}if let Ok(mut h)=history.lock(){h.push(value);if h.len()>600{let n=h.len()-600;h.drain(0..n);}}}}}});}Ok(child)}
fn spawn(cmd:&str,args:&[&str])->Result<Child,String>{Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e|format!("{cmd}: {e}"))}
fn kill(child:&mut Option<Child>){if let Some(mut c)=child.take(){if let Some(mut input)=c.stdin.take(){use std::io::Write;let _=input.write_all(b"q\n");}for _ in 0..20{if c.try_wait().ok().flatten().is_some(){return}std::thread::sleep(Duration::from_millis(50));}let _=c.kill();let _=c.wait();}}
fn ensure_null_sink(name:&str)->Result<(),String>{let known=Command::new("pactl").args(["list","short","sinks"]).output().ok().map(|o|String::from_utf8_lossy(&o.stdout).contains(name)).unwrap_or(false);if !known{run("pactl", &["load-module","module-null-sink",&format!("sink_name={name}"),&format!("sink_properties=device.description={name}")])?;}Ok(())}
fn mic_filters(mode:MicMode,eq:&str)->String{let base=match mode{MicMode::Studio=>"afftdn=nf=-25,acompressor=threshold=0.12:ratio=3:attack=15:release=180,deesser=i=0.35:m=0.5:f=0.5,highpass=f=75, equalizer=f=180:width_type=o:width=1:g=2".replace(", ",","),MicMode::Radio=>"highpass=f=65,bass=g=5:f=110:w=0.7,acompressor=threshold=0.12:ratio=3:attack=15:release=180,alimiter=limit=0.92:level=disabled".into(),MicMode::Low=>"asetrate=44100*0.82,aresample=44100,atempo=1.22".into(),MicMode::High=>"asetrate=44100*1.2,aresample=44100,atempo=0.833".into(),MicMode::Robot=>"afftfilt=real='hypot(re,im)':imag='0'".into(),MicMode::Echo=>"aecho=0.8:0.88:60:0.35".into()};if eq.is_empty(){base}else{format!("{base},{eq}")}}
fn format_time(sec:f32)->String{let tenths=(sec.max(0.)*10.) as u64;format!("{:02}:{:02}.{}",tenths/600,(tenths/10)%60,tenths%10)}
fn chrono_free_timestamp()->String{use std::time::{SystemTime,UNIX_EPOCH};SystemTime::now().duration_since(UNIX_EPOCH).map(|d|d.as_secs().to_string()).unwrap_or_else(|_|"audio".into())}
fn setup_fonts(ctx:&egui::Context){let mut fonts=egui::FontDefinitions::default();let path=["/usr/share/fonts/noto/NotoSans-Regular.ttf","/usr/share/fonts/TTF/DejaVuSans.ttf"].iter().find(|p|Path::new(p).exists());if let Some(path)=path{if let Ok(bytes)=std::fs::read(path){fonts.font_data.insert("nexora_cyrillic".into(),Arc::new(FontData::from_owned(bytes)));fonts.families.entry(FontFamily::Proportional).or_default().insert(0,"nexora_cyrillic".into());}}
    egui_phosphor::add_to_fonts(&mut fonts,egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
}
fn main()->eframe::Result{let options=eframe::NativeOptions{viewport:egui::ViewportBuilder::default().with_inner_size([1180.,820.]).with_min_inner_size([900.,650.]),..Default::default()};eframe::run_native("NexoraFX — аудиостудия",options,Box::new(|cc|{setup_fonts(&cc.egui_ctx);cc.egui_ctx.set_visuals(egui::Visuals::dark());Ok(Box::new(App::default()))}))}
