use eframe::egui::{self, Color32, FontData, FontFamily, FontId, Pos2, Rect, RichText, Stroke, Vec2};
use serde::{Deserialize, Serialize};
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
#[derive(Clone, Copy, PartialEq)] enum MicMode { Natural, Studio, Radio, Low, High, Robot, Echo }
#[derive(Clone, Copy, PartialEq)] enum Preset { Flat, Bass, Cinema, Game, Crystal, Voice }
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct OutputPro { enabled:bool, eq_enabled:bool, bands:[f32;10], noise_enabled:bool, noise_db:f32, compressor_enabled:bool, threshold_db:f32, ratio:f32, attack_ms:f32, release_ms:f32, limiter_enabled:bool, ceiling_db:f32, bass_enabled:bool, bass_db:f32, stereo_enabled:bool, stereo_percent:f32, crossfeed_enabled:bool, crossfeed_strength_pct:f32, crossfeed_range_pct:f32, crystalizer_enabled:bool, crystalizer_intensity_pct:f32 }
impl Default for OutputPro {fn default()->Self{Self{enabled:false,eq_enabled:false,bands:[0.;10],noise_enabled:false,noise_db:20.,compressor_enabled:false,threshold_db:-18.,ratio:3.,attack_ms:15.,release_ms:180.,limiter_enabled:true,ceiling_db:-1.,bass_enabled:false,bass_db:4.,stereo_enabled:false,stereo_percent:25.,crossfeed_enabled:false,crossfeed_strength_pct:20.,crossfeed_range_pct:50.,crystalizer_enabled:false,crystalizer_intensity_pct:20.}}}
impl OutputPro{fn sanitize(&mut self){for x in &mut self.bands{*x=x.clamp(-12.0,12.0);}self.noise_db=self.noise_db.clamp(5.0,35.0);self.threshold_db=self.threshold_db.clamp(-36.0,0.0);self.ratio=self.ratio.clamp(1.0,10.0);self.attack_ms=self.attack_ms.clamp(1.0,100.0);self.release_ms=self.release_ms.clamp(10.0,1000.0);self.ceiling_db=self.ceiling_db.clamp(-6.0,-0.1);self.bass_db=self.bass_db.clamp(0.0,12.0);self.stereo_percent=self.stereo_percent.clamp(0.0,100.0);self.crossfeed_strength_pct=self.crossfeed_strength_pct.clamp(0.0,100.0);self.crossfeed_range_pct=self.crossfeed_range_pct.clamp(0.0,100.0);self.crystalizer_intensity_pct=self.crystalizer_intensity_pct.clamp(-100.0,100.0);}}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct MicPro { enabled:bool, eq_enabled:bool, bands:[f32;10], noise_enabled:bool, noise_db:f32, gate_enabled:bool, gate_threshold_db:f32, gate_range_db:f32, gate_attack_ms:f32, gate_release_ms:f32, compressor_enabled:bool, threshold_db:f32, ratio:f32, attack_ms:f32, release_ms:f32, deesser_enabled:bool, deesser_intensity:f32, deesser_band_percent:f32, limiter_enabled:bool, ceiling_db:f32 }
impl Default for MicPro {fn default()->Self{Self{enabled:false,eq_enabled:false,bands:[0.;10],noise_enabled:false,noise_db:20.,gate_enabled:false,gate_threshold_db:-45.,gate_range_db:-55.,gate_attack_ms:5.,gate_release_ms:180.,compressor_enabled:false,threshold_db:-18.,ratio:3.,attack_ms:15.,release_ms:180.,deesser_enabled:false,deesser_intensity:35.,deesser_band_percent:35.,limiter_enabled:true,ceiling_db:-1.}}}
impl MicPro{fn sanitize(&mut self){for x in &mut self.bands{*x=x.clamp(-12.0,12.0);}self.noise_db=self.noise_db.clamp(5.0,35.0);self.gate_threshold_db=self.gate_threshold_db.clamp(-60.0,-15.0);self.gate_range_db=self.gate_range_db.clamp(-80.0,-3.0);self.gate_attack_ms=self.gate_attack_ms.clamp(1.0,100.0);self.gate_release_ms=self.gate_release_ms.clamp(10.0,1000.0);self.threshold_db=self.threshold_db.clamp(-36.0,0.0);self.ratio=self.ratio.clamp(1.0,10.0);self.attack_ms=self.attack_ms.clamp(1.0,100.0);self.release_ms=self.release_ms.clamp(10.0,1000.0);self.deesser_intensity=self.deesser_intensity.clamp(0.0,100.0);self.deesser_band_percent=self.deesser_band_percent.clamp(5.0,95.0);self.ceiling_db=self.ceiling_db.clamp(-6.0,-0.1);}}
#[derive(Clone, Serialize, Deserialize)]
struct UserPreset {name:String,output:OutputPro,microphone:MicPro,output_volume:f32,microphone_gain:f32}
struct App {
    tab: Workspace, sinks: Vec<Device>, sources: Vec<Device>, sink_idx: usize, source_idx: usize,
    bands: [f32;10], preset: Preset, bass: f32, width: f32, limiter: f32, volume: f32, input_gain: f32,
    output_on: bool, mic_on: bool, mic_monitor: bool, effects_enabled:bool, mic_mode: MicMode, output_pro:OutputPro, mic_pro:MicPro, user_presets:Vec<UserPreset>, preset_name:String, selected_preset:Option<usize>, previous_source:Option<String>, output_dirty_since: Option<Instant>, volume_dirty_since: Option<Instant>, input_gain_dirty_since: Option<Instant>,
    output_child: Option<Child>, output_router: Option<Child>, output_router_thread: Option<std::thread::JoinHandle<()>>, mic_child: Option<Child>, monitor_child: Option<Child>, recorder: Option<Child>,
    recorder_started: Option<Instant>, paused: bool, paused_since: Option<Instant>, paused_total: Duration, recorder_path: String, record_system: bool,
    imported: Option<PathBuf>, processed: Option<PathBuf>, last_recording: Option<PathBuf>, import_status: String, import_process: Option<Child>, import_target: Option<PathBuf>, import_busy: bool, toast: String, toast_until: Instant,
    update_ready: Arc<Mutex<bool>>, update_finished: Arc<Mutex<bool>>, update_checking: Arc<std::sync::atomic::AtomicBool>, update_cancel: Arc<std::sync::atomic::AtomicBool>, update_repo: Option<PathBuf>, updating: bool, update_error: Arc<Mutex<String>>, meter_level: Arc<Mutex<f32>>, meter_history: Arc<Mutex<Vec<f32>>>, last_refresh: Instant, last_volume_sync: Instant,
}
impl Default for App {
    fn default() -> Self {
        let (sinks,sources) = get_devices();
        let mut default_sink=default_device_name("sink");
        let default_source=default_device_name("source");
        let (recovered_sink,recovered_source)=stale_route_targets(default_sink.as_deref(),&sinks,default_source.as_deref(),&sources);
        if let Some(sink)=recovered_sink.as_deref(){if run_quiet("pactl", &["set-default-sink",sink]).is_ok(){default_sink=Some(sink.to_string());move_sink_inputs(sink);}}
        if let Some(source)=recovered_source.as_deref(){let _=run_quiet("pactl", &["set-default-source",source]);}
        let sink_idx=device_index(&sinks,None,default_sink.as_deref());
        let source_idx=device_index(&sources,None,default_source.as_deref());
        let user_presets=load_user_presets();
        let selected_sink=sinks.get(sink_idx).map(|device|device.name.as_str()).unwrap_or("@DEFAULT_SINK@");
        let volume_sink=volume_control_sink(selected_sink,default_sink.as_deref());
        let volume=sink_volume_percent(&volume_sink).unwrap_or(100.0);
        Self { tab:Workspace::Output,sinks,sources,sink_idx,source_idx,bands:[0.;10],preset:Preset::Flat,bass:0.,width:0.,limiter:0.,volume,input_gain:100.,output_on:false,mic_on:false,mic_monitor:false,effects_enabled:true,mic_mode:MicMode::Natural,output_pro:OutputPro::default(),mic_pro:MicPro::default(),user_presets,preset_name:String::new(),selected_preset:None,previous_source:None,output_dirty_since:None,volume_dirty_since:None,input_gain_dirty_since:None,output_child:None,output_router:None,output_router_thread:None,mic_child:None,monitor_child:None,recorder:None,recorder_started:None,paused:false,paused_since:None,paused_total:Duration::ZERO,recorder_path:String::new(),record_system:false,imported:None,processed:None,last_recording:None,import_status:String::new(),import_process:None,import_target:None,import_busy:false,toast:String::new(),toast_until:Instant::now(),update_ready:Arc::new(Mutex::new(false)),update_finished:Arc::new(Mutex::new(false)),update_checking:Arc::new(std::sync::atomic::AtomicBool::new(false)),update_cancel:Arc::new(std::sync::atomic::AtomicBool::new(false)),update_repo:find_update_repo(),updating:false,update_error:Arc::new(Mutex::new(String::new())),meter_level:Arc::new(Mutex::new(0.0)),meter_history:Arc::new(Mutex::new(Vec::new())),last_refresh:Instant::now()-Duration::from_secs(30),last_volume_sync:Instant::now() }
    }
}
impl App {
    fn notify(&mut self, text: impl Into<String>) { self.toast=text.into(); self.toast_until=Instant::now()+Duration::from_secs(4); }
    fn sink(&self)->String { self.sinks.get(self.sink_idx).map(|d|d.name.clone()).unwrap_or_else(||"@DEFAULT_SINK@".into()) }
    fn source(&self)->String { self.sources.get(self.source_idx).map(|d|d.name.clone()).unwrap_or_else(||"@DEFAULT_SOURCE@".into()) }
    fn refresh_devices(&mut self){let old_sink=self.sink();let old_source=self.source();let default_sink=default_device_name("sink");let default_source=default_device_name("source");let (sinks,sources)=get_devices();let sink_missing=!sinks.iter().any(|d|d.name==old_sink);let source_missing=!sources.iter().any(|d|d.name==old_source);self.sink_idx=device_index(&sinks,Some(old_sink.as_str()),default_sink.as_deref());self.source_idx=device_index(&sources,Some(old_source.as_str()),default_source.as_deref());self.sinks=sinks;self.sources=sources;if sink_missing&&self.output_on{self.output_on=false;self.stop_output();}if source_missing&&self.mic_on{self.stop_mic();}if sink_missing||source_missing{self.notify("Список устройств обновлён; отключённое устройство остановлено");}else{self.notify("Список аудиоустройств обновлён");}}
    fn filters(&self)->String {
        if !self.effects_enabled{return String::new();}
        if self.output_pro.enabled {
            let mut f=Vec::new();
            if self.output_pro.eq_enabled { for (i,(_,hz)) in BANDS.iter().enumerate(){let gain=self.output_pro.bands[i];if gain.abs()>0.05{f.push(format!("equalizer=f={hz}:width_type=o:width=1:g={gain:.2}"));}} }
            if self.output_pro.noise_enabled{f.push(format!("afftdn=nf=-{:.1}",self.output_pro.noise_db));}
            if self.output_pro.crystalizer_enabled&&self.output_pro.crystalizer_intensity_pct.abs()>0.05{f.push(crystalizer_filter(self.output_pro.crystalizer_intensity_pct));}
            if self.output_pro.compressor_enabled{f.push(compressor_filter(self.output_pro.threshold_db,self.output_pro.ratio,self.output_pro.attack_ms,self.output_pro.release_ms));}
            if self.output_pro.bass_enabled&&self.output_pro.bass_db>0.0{f.push(format!("bass=g={:.1}:f=90:w=0.6",self.output_pro.bass_db));}
            if self.output_pro.stereo_enabled&&self.output_pro.stereo_percent>0.0{f.push(format!("extrastereo=m={:.2}:c=0.8",1.0+self.output_pro.stereo_percent/100.0));}
            if self.output_pro.crossfeed_enabled{f.push(crossfeed_filter(self.output_pro.crossfeed_strength_pct,self.output_pro.crossfeed_range_pct));}
            if self.output_pro.limiter_enabled{f.push(limiter_filter(self.output_pro.ceiling_db));}
            f.join(",")
        } else { self.simple_output_filters() }
    }
    fn simple_output_filters(&self)->String{let mut f=Vec::new();for(i,(_,hz))in BANDS.iter().enumerate(){if self.bands[i].abs()>0.05{f.push(format!("equalizer=f={hz}:width_type=o:width=1:g={:.2}",self.bands[i]));}}if self.bass>0.05{f.push(format!("bass=g={:.1}:f=90:w=0.6",self.bass*8.));}if self.width>0.05{f.push(format!("extrastereo=m={:.2}:c=0.8",1.0+self.width*1.5));}if self.limiter>0.05{f.push(format!("alimiter=limit={:.3}:attack=5:release=250:level=disabled",1.0-self.limiter*0.48));}f.join(",")}
    fn preset(&mut self,p:Preset){ self.output_pro.enabled=false;self.preset=p; self.bands=[0.;10]; self.bass=0.;self.width=0.;self.limiter=0.15;
        match p { Preset::Bass=>{self.bands=[5.,4.,3.,1.,0.,0.,0.,0.,0.,0.];self.bass=0.75;},Preset::Cinema=>{self.bands=[1.,1.,0.,-1.,-1.,0.,1.,2.,2.,1.];self.width=0.85;self.limiter=0.22;},Preset::Game=>{self.bands=[-2.,-1.,0.,1.,2.,3.,4.,4.,2.,0.];self.width=0.25;self.limiter=0.3;},Preset::Crystal=>{self.bands=[1.,1.,0.,0.,-1.,0.,1.,2.,3.,2.];self.width=0.25;},Preset::Voice=>{self.bands=[-2.,-1.,0.,1.,2.,3.,3.,2.,0.,-1.];self.bass=0.1;},Preset::Flat=>{self.limiter=0.;} }
        if self.output_on { self.output_dirty_since=Some(Instant::now()); }
    }
    fn cleanup_dead(&mut self){
        if let Some(ok)=reap(&mut self.output_child){if self.output_on{self.output_on=false;self.stop_output();}if !ok{self.notify("Поток вывода FFmpeg завершился с ошибкой");}}
        if let Some(ok)=reap(&mut self.mic_child){self.stop_mic();if !ok{self.notify("Поток микрофона FFmpeg завершился с ошибкой");}}
        if let Some(ok)=reap(&mut self.monitor_child){self.mic_monitor=false;if !ok{self.notify("Мониторинг микрофона остановлен");}}
        if let Some(ok)=reap(&mut self.recorder){self.recorder_started=None;self.paused=false;self.paused_since=None;self.paused_total=Duration::ZERO;if ok{self.notify("Запись завершена и сохранена");}else{self.notify("Запись остановилась с ошибкой FFmpeg");}}
        if reap(&mut self.output_router).is_some(){if let Some(thread)=self.output_router_thread.take(){let _=thread.join();}if self.output_on{self.output_on=false;self.stop_output();self.notify("Маршрутизация остановлена; устройство вывода не переключено");}}
    }
    fn mark_output_dirty(&mut self){self.output_dirty_since=Some(Instant::now());}
    fn restart_output(&mut self){self.stop_output_router();kill(&mut self.output_child);if self.output_on{let result=self.launch_output_bridge().and_then(|_|self.start_output_router()).and_then(|_|move_user_sink_inputs("nexorafx_output",self.output_child.as_ref().map(Child::id)));if let Err(e)=result{self.output_on=false;self.stop_output();self.notify(format!("Не удалось обновить цепочку: {e}"));}}}
    fn start_output(&mut self)->Result<(),String>{ensure_null_sink("nexorafx_output")?;self.launch_output_bridge()?;if let Err(error)=self.start_output_router(){kill(&mut self.output_child);return Err(error)}move_user_sink_inputs("nexorafx_output",self.output_child.as_ref().map(Child::id))?;self.output_dirty_since=None;Ok(())}
    fn launch_output_bridge(&mut self)->Result<(),String>{let input="nexorafx_output.monitor";let out=self.sink();let filters=with_meter(&self.filters());let args=["-hide_banner","-loglevel","info","-nostats","-threads","1","-filter_threads","1","-f","pulse","-fragment_size","4096","-i",input,"-af",filters.as_str(),"-name","NexoraFX","-stream_name","NexoraFX обработка","-buffer_duration","40","-f","pulse",out.as_str()];self.output_child=Some(spawn_meter("ffmpeg",&args,self.meter_level.clone(),self.meter_history.clone(),false)?);Ok(())}
    fn start_output_router(&mut self)->Result<(),String>{
        let target="nexorafx_output";
        let excluded_pid=self.output_child.as_ref().map(Child::id).ok_or_else(||"Не запущен аудиомост NexoraFX".to_string())?;
        let mut child=Command::new("pactl").arg("subscribe").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e|format!("pactl subscribe: {e}"))?;
        let Some(stdout)=child.stdout.take()else{let _=child.kill();let _=child.wait();return Err("Не удалось открыть уведомления аудиосервера".into())};
        let thread=std::thread::Builder::new().name("nexorafx-pactl-router".into()).spawn(move||{
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok){
                let Some(id)=parse_new_sink_input_event(&line)else{continue};
                let Some((sink_id,pid))=sink_input_route(id)else{continue};
                let Ok(internal_sinks)=internal_sink_indices()else{continue};
                if internal_sinks.contains(&sink_id)||pid==Some(excluded_pid){continue}
                let _=run_quiet("pactl", &["move-sink-input",&id.to_string(),target]);
            }
        });
        let thread=match thread{Ok(thread)=>thread,Err(error)=>{let _=child.kill();let _=child.wait();return Err(format!("Не удалось запустить обработчик аудиомаршрутизации: {error}"));}};
        self.output_router=Some(child);
        self.output_router_thread=Some(thread);
        Ok(())
    }
    fn stop_output_router(&mut self){kill(&mut self.output_router);if let Some(thread)=self.output_router_thread.take(){let _=thread.join();}}
    fn stop_output(&mut self){self.stop_output_router();kill(&mut self.output_child);self.output_dirty_since=None;let sink=self.sink();if default_device_name("sink").as_deref()==Some("nexorafx_output"){let _=run_quiet("pactl", &["set-default-sink",sink.as_str()]);}move_sink_inputs_from("nexorafx_output",&sink);if let Ok(mut v)=self.meter_level.lock(){*v=0.0;}}
    fn sync_system_volume(&mut self){if self.volume_dirty_since.is_some()||self.last_volume_sync.elapsed()<Duration::from_millis(500){return}self.last_volume_sync=Instant::now();let selected=self.sink();let system_default=default_device_name("sink");let target=volume_control_sink(&selected,system_default.as_deref());if let Some(volume)=sink_volume_percent(target){if (volume-self.volume).abs()>0.5{self.volume=volume;}}}
    fn apply_pending_controls(&mut self){let debounce=Duration::from_millis(180);if self.output_on&&self.output_dirty_since.map(|t|t.elapsed()>=debounce).unwrap_or(false){self.output_dirty_since=None;self.restart_output();}if self.volume_dirty_since.map(|t|t.elapsed()>=debounce).unwrap_or(false){self.volume_dirty_since=None;let selected=self.sink();let system_default=default_device_name("sink");let target=volume_control_sink(&selected,system_default.as_deref());let _=run("pactl", &["set-sink-volume",target,&format!("{:.0}%",self.volume)]);}if self.input_gain_dirty_since.map(|t|t.elapsed()>=debounce).unwrap_or(false){self.input_gain_dirty_since=None;let _=run("pactl", &["set-source-volume",self.source().as_str(),&format!("{:.0}%",self.input_gain)]);}}
    fn mic_filter_chain(&self)->String{if !self.effects_enabled{String::new()}else if self.mic_pro.enabled{mic_filters(self.mic_mode,"",Some(&self.mic_pro))}else{mic_filters(self.mic_mode,"",None)}}
    fn toggle_effects(&mut self){self.effects_enabled=!self.effects_enabled;if self.output_on{self.mark_output_dirty();}let mic_was_on=self.mic_on;if mic_was_on{self.stop_mic();if let Err(error)=self.start_mic(){self.stop_mic();self.notify(format!("Не удалось переключить эффекты микрофона: {error}"));return}self.mic_on=true;}self.notify(if self.effects_enabled{"Все эффекты включены"}else{"Все эффекты отключены; звук проходит без фильтров"});}
    fn start_mic(&mut self)->Result<(),String>{
        ensure_null_sink("nexorafx_mic")?;
        let source=self.source(); let filters=with_meter(&self.mic_filter_chain());
        let args=["-hide_banner","-loglevel","info","-threads","1","-filter_threads","1","-f","pulse","-fragment_size","4096","-i",source.as_str(),"-af",filters.as_str(),"-buffer_duration","40","-f","pulse","nexorafx_mic"];
        self.mic_child=Some(spawn_meter("ffmpeg",&args,self.meter_level.clone(),self.meter_history.clone(),false)?);
        if self.mic_monitor { self.start_monitor()?; }
        self.previous_source=Command::new("pactl").args(["get-default-source"]).output().ok().filter(|o|o.status.success()).map(|o|String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s|!s.is_empty()).or_else(||Some(source));
        if let Err(e)=run("pactl", &["set-default-source","nexorafx_mic.monitor"]){self.stop_mic();return Err(format!("Не удалось включить обработанный микрофон как источник по умолчанию: {e}"));}
        Ok(())
    }
    fn start_monitor(&mut self)->Result<(),String>{
        let out=self.sink();let args=["-hide_banner","-loglevel","error","-threads","1","-filter_threads","1","-f","pulse","-i","nexorafx_mic.monitor","-f","pulse",out.as_str()];
        self.monitor_child=Some(spawn("ffmpeg",&args)?);Ok(())
    }
    fn toggle_mic(&mut self){if self.mic_on{self.stop_mic();}else{match self.start_mic(){Ok(())=>self.mic_on=true,Err(e)=>{self.stop_mic();self.notify(format!("Микрофон: {e}"))}}}}
    fn stop_mic(&mut self){kill(&mut self.mic_child);kill(&mut self.monitor_child);self.mic_on=false;if let Some(source)=self.previous_source.take(){let _=run("pactl", &["set-default-source",source.as_str()]);}if let Ok(mut v)=self.meter_level.lock(){*v=0.0;}}
    fn start_recording(&mut self){
        if self.recorder.is_some(){return}
        let base=PathBuf::from(std::env::var("HOME").unwrap_or_else(|_|".".into())).join("Nexora/Media/Audio");
        if let Err(e)=std::fs::create_dir_all(&base){self.notify(format!("Не удалось создать папку записи: {e}"));return;}
        let chosen=if self.recorder_path.trim().is_empty(){"wav".to_string()}else{self.recorder_path.trim().trim_start_matches('.').to_lowercase()};
        let ext=if ["wav","mp3","flac"].contains(&chosen.as_str()){chosen.as_str()}else{"wav"};
        let path=non_overwriting_path(&base.join(format!("Запись_{}.{}",chrono_free_timestamp(),ext)));
        if let Ok(mut history)=self.meter_history.lock(){history.clear();}
        let default_sink=if self.record_system&&!self.output_on{default_device_name("sink")}else{None};
        let input=if self.record_system{system_recording_source(self.output_on,default_sink.as_deref(),self.sinks.get(self.sink_idx).map(|device|device.name.as_str()))}else{Some(self.source())};
        let Some(input)=input else{self.notify("Не удалось определить устройство для записи системного звука");return};
        let filters=if self.record_system{self.filters()}else{self.mic_filter_chain()};
        let filters=with_meter(&filters);
        let mut args=vec!["-n","-hide_banner","-loglevel","info","-threads","1","-filter_threads","1","-f","pulse","-i",input.as_str(),"-af",filters.as_str()];
        match ext {"mp3"=>args.extend(["-codec:a","libmp3lame","-q:a","2"]),"flac"=>args.extend(["-codec:a","flac"]),_=>args.extend(["-codec:a","pcm_s16le"]) }
        args.push(path.to_str().unwrap_or("recording.wav"));
        match spawn_meter("ffmpeg",&args,self.meter_level.clone(),self.meter_history.clone(),true){Ok(c)=>{self.last_recording=Some(path.clone());self.recorder=Some(c);self.recorder_started=Some(Instant::now());self.paused=false;self.paused_since=None;self.paused_total=Duration::ZERO;self.notify("Запись началась");},Err(e)=>self.notify(format!("Не удалось начать запись: {e}"))}
    }
    fn pause_recording(&mut self){if let Some(c)=self.recorder.as_mut(){unsafe{libc::kill(c.id() as i32,if self.paused{libc::SIGCONT}else{libc::SIGSTOP});}if self.paused{if let Some(since)=self.paused_since.take(){self.paused_total+=since.elapsed();}}else{self.paused_since=Some(Instant::now());}self.paused=!self.paused;}}
    fn stop_recording(&mut self){if self.paused{if let Some(c)=self.recorder.as_mut(){unsafe{libc::kill(c.id() as i32,libc::SIGCONT);}}}let saved=finish_recording(&mut self.recorder);self.recorder_started=None;self.paused=false;self.paused_since=None;self.paused_total=Duration::ZERO;if saved{self.notify("Запись сохранена в Nexora/Media/Audio");}else{self.notify("Не удалось корректно завершить запись; файл может быть неполным");}}
    fn process_import(&mut self,kind:&str){
        if self.import_busy{return}if self.recorder.is_some(){self.notify("Остановите запись перед обработкой файла");return}
        let Some(path)=self.imported.clone().or_else(||self.last_recording.clone()) else{self.notify("Сначала выберите файл или сделайте запись");return};
        let mut filters=match kind {"тишина"=>"silenceremove=start_periods=1:start_threshold=-45dB:start_silence=0.15:stop_periods=-1:stop_threshold=-45dB:stop_silence=0.25".to_string(),"бас"=>"bass=g=8:f=90:w=0.6,alimiter=limit=0.92:attack=5:release=250:level=disabled".to_string(),_=>"afftdn=nf=-25,acompressor=threshold=0.12:ratio=3:attack=15:release=300,alimiter=limit=0.92:attack=5:release=250:level=disabled".to_string()};
        if kind=="вокал" && !self.filters().is_empty(){filters=format!("{},{}",self.filters(),filters);}
        let target=non_overwriting_path(&path.with_file_name(format!("{}_Nexora.wav",path.file_stem().unwrap_or_default().to_string_lossy())));
        let mut command=Command::new("ffmpeg");command.args(["-n","-hide_banner","-loglevel","error","-threads","1","-filter_threads","1","-i"]).arg(&path).args(["-af",filters.as_str(),"-c:a","pcm_s16le"]).arg(&target).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        match command.spawn(){Ok(child)=>{self.import_process=Some(child);self.import_target=Some(target);self.import_busy=true;self.import_status="Идёт обработка файла…".into();},Err(e)=>{self.import_status=format!("Не удалось запустить ffmpeg: {e}");self.notify("Ошибка запуска обработки");}}
    }
    fn poll_import(&mut self){
        let finished=match self.import_process.as_mut(){Some(c)=>match c.try_wait(){Ok(Some(s))=>Some(Ok(s.success())),Err(e)=>Some(Err(e.to_string())),_=>None},None=>None};
        if let Some(result)=finished{self.import_process.take();self.import_busy=false;match result{Ok(true)=>if let Some(path)=self.import_target.take(){self.processed=Some(path.clone());self.import_status=format!("Обработанный файл: {}",path.display());self.notify("Обработка завершена");},Ok(false)=>{self.import_target=None;self.import_status="Ошибка FFmpeg при обработке файла".into();},Err(e)=>{self.import_target=None;self.import_status=format!("Ошибка ожидания FFmpeg: {e}");}}}
    }
    fn check_update(&mut self){use std::sync::atomic::Ordering;let Some(root)=self.update_repo.clone() else{return};if self.update_checking.swap(true,Ordering::AcqRel){return}let ready=self.update_ready.clone();let checking=self.update_checking.clone();let cancel=self.update_cancel.clone();std::thread::spawn(move||{let fetched=git_fetch_bounded(&root,&cancel).is_ok();let ahead=if !fetched||cancel.load(Ordering::Acquire){false}else{Command::new("git").args(["rev-list","--count","HEAD..@{u}"]).current_dir(&root).output().ok().filter(|o|o.status.success()).map(|o|String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().unwrap_or(0)>0).unwrap_or(false)};if let Ok(mut r)=ready.lock(){*r=ahead;}checking.store(false,Ordering::Release);});}
    fn do_update(&mut self){let Some(root)=self.update_repo.clone() else{self.notify("Не найден исходный каталог для обновления");return};self.updating=true;if let Ok(mut done)=self.update_finished.lock(){*done=false;}if let Ok(mut message)=self.update_error.lock(){message.clear();}let err=self.update_error.clone();let finished=self.update_finished.clone();let cancel=self.update_cancel.clone();std::thread::spawn(move||{let result=(||->Result<(),String>{run_at(&root,"git", &["pull","--ff-only"],&cancel)?;run_at(&root,"cargo", &["build","--release"],&cancel)?;if cancel.load(std::sync::atomic::Ordering::Acquire){return Err("Обновление отменено".into());}let bin=root.join("target/release/nexora-fx");let dest=PathBuf::from(std::env::var("HOME").unwrap_or_else(|_|".".into())).join("Nexora/Bin/nexora-fx");install_binary_atomically(&bin,&dest)?;Command::new(&dest).spawn().map_err(|e|e.to_string())?;Ok(())})();if let Err(e)=result{if let Ok(mut x)=err.lock(){*x=e;}}if let Ok(mut done)=finished.lock(){*done=true;}});}
}
impl Drop for App {fn drop(&mut self){self.update_cancel.store(true,std::sync::atomic::Ordering::Release);if self.output_on{self.stop_output();}else{self.stop_output_router();kill(&mut self.output_child);}self.stop_mic();self.stop_recording();kill(&mut self.import_process);}}
impl eframe::App for App {
 fn update(&mut self,ctx:&egui::Context,_:&mut eframe::Frame){
    self.cleanup_dead();self.apply_pending_controls();self.sync_system_volume();self.poll_import();if self.updating&&*self.update_finished.lock().unwrap_or_else(|e|e.into_inner()){self.updating=false;let e=self.update_error.lock().unwrap_or_else(|x|x.into_inner()).clone();if e.is_empty(){self.notify("Обновление собрано; перезапускаю приложение");ctx.send_viewport_cmd(egui::ViewportCommand::Close);}else{self.notify(format!("Ошибка обновления: {e}"));}} if self.last_refresh.elapsed()>Duration::from_secs(1800){self.last_refresh=Instant::now();self.check_update();} let live=self.output_on||self.mic_on||self.recorder.is_some()||self.import_busy||self.updating;ctx.request_repaint_after(if live{Duration::from_millis(90)}else{Duration::from_secs(1)});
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
 fn professional_output_ui(&mut self,ui:&mut egui::Ui){
    let before=self.output_pro.clone();let old_volume=self.volume;
    ui.collapsing("Профессиональные настройки",|ui|{
        ui.checkbox(&mut self.output_pro.enabled,"Включить ручную цепочку обработки выхода");
        ui.label(RichText::new("Настройки применяются к реальному потоку FFmpeg. Выключите цепочку, чтобы вернуться к простым пресетам.").color(MUTED).size(11.));
        if self.output_pro.enabled{
            ui.add_space(8.);professional_slider(ui,"Громкость выхода",&mut self.volume,0.0..=150.0,"%","Свыше 100% усиливает сигнал и может вызвать клиппинг или опасную громкость.");if button(ui,"Сбросить громкость",MUTED){self.volume=100.0;}
            if self.volume>100.0{ui.label(RichText::new("Внимание: уровень выше 100% может повредить слух и перегрузить выход.").color(ORANGE));}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.output_pro.eq_enabled,"10-полосный эквалайзер");if button(ui,"Сбросить эквалайзер",MUTED){self.output_pro.bands=[0.;10];self.output_pro.eq_enabled=false;}});
            ui.label(RichText::new("Усиление каждой полосы задаётся в дБ; ноль не меняет звук.").color(MUTED).size(11.));
            if self.output_pro.eq_enabled{ui.horizontal_wrapped(|ui|for(i,(label,_))in BANDS.iter().enumerate(){ui.vertical(|ui|{ui.label(RichText::new(format!("{:.1} дБ",self.output_pro.bands[i])).color(CYAN).size(10.));ui.add(egui::Slider::new(&mut self.output_pro.bands[i],-12.0..=12.0).vertical().show_value(false));ui.label(RichText::new(*label).size(9.).color(MUTED));});});}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.output_pro.noise_enabled,"Шумоподавление");if button(ui,"Сбросить шумоподавление",MUTED){self.output_pro.noise_enabled=false;self.output_pro.noise_db=20.;}});
            if self.output_pro.noise_enabled{professional_slider(ui,"Подавление шума",&mut self.output_pro.noise_db,5.0..=35.0,"дБ","FFmpeg afftdn: большее значение сильнее подавляет постоянный фон, но может приглушать детали.");}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.output_pro.crystalizer_enabled,"Кристаллизатор (детализация)");if button(ui,"Сбросить кристаллизатор",MUTED){self.output_pro.crystalizer_enabled=false;self.output_pro.crystalizer_intensity_pct=20.;}});
            if self.output_pro.crystalizer_enabled{professional_slider(ui,"Интенсивность детализации",&mut self.output_pro.crystalizer_intensity_pct,-100.0..=100.0,"%","FFmpeg crystalizer подчёркивает быстрые изменения сигнала. Положительные значения могут сделать звук резче; отрицательные смягчают транзиенты. Начинайте с малого и сравнивайте при одинаковой громкости. Без лимитера повышенные пики могут вызвать клиппинг.");}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.output_pro.compressor_enabled,"Компрессор");if button(ui,"Сбросить компрессор",MUTED){self.output_pro.compressor_enabled=false;self.output_pro.threshold_db=-18.;self.output_pro.ratio=3.;self.output_pro.attack_ms=15.;self.output_pro.release_ms=180.;}});
            if self.output_pro.compressor_enabled{professional_slider(ui,"Порог срабатывания",&mut self.output_pro.threshold_db,-36.0..=0.0,"дБFS","Компрессия начинается выше заданного уровня.");professional_slider(ui,"Степень сжатия",&mut self.output_pro.ratio,1.0..=10.0,":1","Чем выше отношение, тем сильнее уменьшается динамика.");professional_slider(ui,"Атака",&mut self.output_pro.attack_ms,1.0..=100.0,"мс","Время реакции на превышение порога.");professional_slider(ui,"Восстановление",&mut self.output_pro.release_ms,10.0..=1000.0,"мс","Время возврата к обычному уровню.");}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.output_pro.limiter_enabled,"Лимитер");if button(ui,"Сбросить лимитер",MUTED){self.output_pro.limiter_enabled=true;self.output_pro.ceiling_db=-1.;}});
            if self.output_pro.limiter_enabled{professional_slider(ui,"Потолок",&mut self.output_pro.ceiling_db,-6.0..=-0.1,"дБFS","Безопасное значение по умолчанию: −1 дБFS.");}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.output_pro.bass_enabled,"Усилитель баса");if button(ui,"Сбросить бас",MUTED){self.output_pro.bass_enabled=false;self.output_pro.bass_db=4.;}});
            if self.output_pro.bass_enabled{professional_slider(ui,"Усиление баса",&mut self.output_pro.bass_db,0.0..=12.0,"дБ","Умеренное усиление снижает риск клиппинга и перегруза динамиков.");}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.output_pro.stereo_enabled,"Расширение стерео");if button(ui,"Сбросить ширину",MUTED){self.output_pro.stereo_enabled=false;self.output_pro.stereo_percent=25.;}});
            if self.output_pro.stereo_enabled{professional_slider(ui,"Ширина стерео",&mut self.output_pro.stereo_percent,0.0..=100.0,"%","Расширение может ухудшить моносовместимость; проверьте звучание на своих колонках.");}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.output_pro.crossfeed_enabled,"Crossfeed для наушников");if button(ui,"Сбросить crossfeed",MUTED){self.output_pro.crossfeed_enabled=false;self.output_pro.crossfeed_strength_pct=20.;self.output_pro.crossfeed_range_pct=50.;}});
            if self.output_pro.crossfeed_enabled{professional_slider(ui,"Сила crossfeed",&mut self.output_pro.crossfeed_strength_pct,0.0..=100.0,"%","Слегка смешивает каналы для уменьшения утомления в наушниках. Для первого прослушивания используйте небольшое значение; на колонках оставьте выключенным.");professional_slider(ui,"Ширина сцены",&mut self.output_pro.crossfeed_range_pct,0.0..=100.0,"%","Настройка частотного диапазона перекрёстного сигнала. Не включайте одновременно расширение стерео при первой настройке.");}
        }else{ui.label(RichText::new("Профессиональные эффекты выключены; готовые пресеты и простой эквалайзер продолжают работать.").color(MUTED).size(11.));}
    });
    if self.output_pro!=before&&self.output_on{self.mark_output_dirty();}
    if (old_volume-self.volume).abs()>0.01{self.volume_dirty_since=Some(Instant::now());}
 }
 fn professional_mic_ui(&mut self,ui:&mut egui::Ui){
    let before=self.mic_pro.clone();let old_gain=self.input_gain;
    ui.collapsing("Профессиональные настройки",|ui|{
        ui.checkbox(&mut self.mic_pro.enabled,"Включить ручную цепочку обработки микрофона");
        ui.label(RichText::new("Настройки применяются к обработанному микрофонному потоку. Выключите цепочку, чтобы пользоваться простыми режимами голоса.").color(MUTED).size(11.));
        if self.mic_pro.enabled{
            ui.add_space(8.);professional_slider(ui,"Уровень входа",&mut self.input_gain,0.0..=150.0,"%","Более 100% повышает риск клиппинга; начинайте с низкого уровня.");if button(ui,"Сбросить уровень входа",MUTED){self.input_gain=100.0;}
            if self.input_gain>100.0{ui.label(RichText::new("Внимание: вход выше 100% может перегрузить микрофонный сигнал.").color(ORANGE));}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.mic_pro.eq_enabled,"10-полосный эквалайзер");if button(ui,"Сбросить эквалайзер",MUTED){self.mic_pro.bands=[0.;10];self.mic_pro.eq_enabled=false;}});
            ui.label(RichText::new("Коррекция частот микрофона, от −12 до +12 дБ на полосу.").color(MUTED).size(11.));
            if self.mic_pro.eq_enabled{ui.horizontal_wrapped(|ui|for(i,(label,_))in BANDS.iter().enumerate(){ui.vertical(|ui|{ui.label(RichText::new(format!("{:.1} дБ",self.mic_pro.bands[i])).color(CYAN).size(10.));ui.add(egui::Slider::new(&mut self.mic_pro.bands[i],-12.0..=12.0).vertical().show_value(false));ui.label(RichText::new(*label).size(9.).color(MUTED));});});}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.mic_pro.noise_enabled,"Шумоподавление");if button(ui,"Сбросить шумоподавление",MUTED){self.mic_pro.noise_enabled=false;self.mic_pro.noise_db=20.;}});
            if self.mic_pro.noise_enabled{professional_slider(ui,"Подавление шума",&mut self.mic_pro.noise_db,5.0..=35.0,"дБ","FFmpeg afftdn уменьшает постоянный фон; чрезмерное значение может искажать голос.");}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.mic_pro.gate_enabled,"Шумовой гейт");if button(ui,"Сбросить гейт",MUTED){self.mic_pro.gate_enabled=false;self.mic_pro.gate_threshold_db=-45.;self.mic_pro.gate_range_db=-55.;self.mic_pro.gate_attack_ms=5.;self.mic_pro.gate_release_ms=180.;}});
            if self.mic_pro.gate_enabled{professional_slider(ui,"Порог гейта",&mut self.mic_pro.gate_threshold_db,-60.0..=-15.0,"дБFS","Тише порога звук плавно приглушается. Начинайте с −45 дБFS; высокий порог может обрезать тихие слоги.");professional_slider(ui,"Приглушение ниже порога",&mut self.mic_pro.gate_range_db,-80.0..=-3.0,"дБ","Сильнее приглушает паузы, но агрессивное значение может звучать неестественно.");professional_slider(ui,"Атака гейта",&mut self.mic_pro.gate_attack_ms,1.0..=100.0,"мс","Как быстро гейт открывается перед началом речи.");professional_slider(ui,"Восстановление гейта",&mut self.mic_pro.gate_release_ms,10.0..=1000.0,"мс","Плавность закрытия гейта после речи.");}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.mic_pro.compressor_enabled,"Компрессор");if button(ui,"Сбросить компрессор",MUTED){self.mic_pro.compressor_enabled=false;self.mic_pro.threshold_db=-18.;self.mic_pro.ratio=3.;self.mic_pro.attack_ms=15.;self.mic_pro.release_ms=180.;}});
            if self.mic_pro.compressor_enabled{professional_slider(ui,"Порог срабатывания",&mut self.mic_pro.threshold_db,-36.0..=0.0,"дБFS","Снижает громкие пики выше порога.");professional_slider(ui,"Степень сжатия",&mut self.mic_pro.ratio,1.0..=10.0,":1","Сильное сжатие повышает среднюю громкость и шум.");professional_slider(ui,"Атака",&mut self.mic_pro.attack_ms,1.0..=100.0,"мс","Скорость реакции на громкие звуки.");professional_slider(ui,"Восстановление",&mut self.mic_pro.release_ms,10.0..=1000.0,"мс","Время восстановления динамики.");}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.mic_pro.deesser_enabled,"Де-эссер");if button(ui,"Сбросить де-эссер",MUTED){self.mic_pro.deesser_enabled=false;self.mic_pro.deesser_intensity=35.;self.mic_pro.deesser_band_percent=35.;}});
            if self.mic_pro.deesser_enabled{professional_slider(ui,"Интенсивность",&mut self.mic_pro.deesser_intensity,0.0..=100.0,"%","Насколько сильно сглаживаются шипящие звуки.");professional_slider(ui,"Область частот",&mut self.mic_pro.deesser_band_percent,5.0..=95.0,"% Найквиста","Частотная область задана как доля частоты Найквиста, чтобы работать при разных частотах дискретизации.");}
            ui.separator();
            ui.horizontal(|ui|{ui.checkbox(&mut self.mic_pro.limiter_enabled,"Лимитер");if button(ui,"Сбросить лимитер",MUTED){self.mic_pro.limiter_enabled=true;self.mic_pro.ceiling_db=-1.;}});
            if self.mic_pro.limiter_enabled{professional_slider(ui,"Потолок",&mut self.mic_pro.ceiling_db,-6.0..=-0.1,"дБFS","Защита от цифровых пиков; безопасное значение по умолчанию −1 дБFS.");}
        }else{ui.label(RichText::new("Профессиональные эффекты выключены; готовые режимы микрофона остаются без изменений.").color(MUTED).size(11.));}
    });
    if self.mic_pro!=before&&self.mic_on{self.stop_mic();self.toggle_mic();}
    if (old_gain-self.input_gain).abs()>0.01{self.input_gain_dirty_since=Some(Instant::now());}
 }
 fn user_presets_ui(&mut self,ui:&mut egui::Ui){
    ui.collapsing("Пользовательские пресеты",|ui|{
        ui.label(RichText::new("Сохраняются параметры профессиональной цепочки, уровни громкости и состояния эффектов на этом компьютере.").color(MUTED).size(11.));
        ui.horizontal(|ui|{ui.add(egui::TextEdit::singleline(&mut self.preset_name).hint_text("Название пресета").desired_width(170.));if button(ui,"Сохранить",CYAN){self.save_user_preset();}});
        let selected=self.selected_preset;let title=selected.and_then(|i|self.user_presets.get(i).map(|p|p.name.clone())).unwrap_or_else(||"Выберите пресет".into());
        egui::ComboBox::from_id_salt("user-preset-list").selected_text(title).show_ui(ui,|ui|{for(i,preset)in self.user_presets.iter().enumerate(){ui.selectable_value(&mut self.selected_preset,Some(i),&preset.name);}});
        ui.horizontal(|ui|{if button(ui,"Загрузить",PURPLE){if let Some(i)=self.selected_preset{self.apply_user_preset(i);}}if button(ui,"Удалить",ORANGE){self.delete_user_preset();}});
        ui.label(RichText::new(format!("Сохранено: {} из 20",self.user_presets.len())).color(MUTED).size(10.));
    });
 }
 fn save_user_preset(&mut self){let name=self.preset_name.trim().to_string();if name.is_empty()||name.chars().count()>40{self.notify("Введите название до 40 символов");return}let item=UserPreset{name:name.clone(),output:self.output_pro.clone(),microphone:self.mic_pro.clone(),output_volume:self.volume,microphone_gain:self.input_gain};let mut updated=self.user_presets.clone();let selected=if let Some(i)=updated.iter().position(|p|p.name.eq_ignore_ascii_case(&name)){updated[i]=item;i}else if updated.len()<20{updated.push(item);updated.len()-1}else{self.notify("Достигнут лимит: 20 пользовательских пресетов");return};match save_user_presets(&updated){Ok(())=>{self.user_presets=updated;self.selected_preset=Some(selected);self.notify("Пользовательский пресет сохранён");},Err(e)=>self.notify(format!("Не удалось сохранить пресет: {e}")),}
 }
 fn apply_user_preset(&mut self,index:usize){let Some(profile)=self.user_presets.get(index).cloned() else{return};let mic_was_on=self.mic_on;self.output_pro=profile.output;self.output_pro.sanitize();self.mic_pro=profile.microphone;self.mic_pro.sanitize();self.volume=profile.output_volume.clamp(0.0,150.0);self.input_gain=profile.microphone_gain.clamp(0.0,150.0);self.volume_dirty_since=Some(Instant::now());self.input_gain_dirty_since=Some(Instant::now());if self.output_on{self.mark_output_dirty();}if mic_was_on{self.stop_mic();self.toggle_mic();}self.notify(format!("Загружен пресет: {}",profile.name));}
 fn delete_user_preset(&mut self){let Some(i)=self.selected_preset else{return};if i>=self.user_presets.len(){self.selected_preset=None;return}let mut updated=self.user_presets.clone();updated.remove(i);match save_user_presets(&updated){Ok(())=>{self.user_presets=updated;self.selected_preset=None;self.notify("Пресет удалён");},Err(e)=>self.notify(format!("Не удалось сохранить список пресетов: {e}")),}}
 fn output_ui(&mut self,ui:&mut egui::Ui){
    ui.horizontal(|ui|{
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width()*0.58,ui.available_height()),egui::Layout::top_down(egui::Align::Min),|ui|{
            section(ui,"УСТРОЙСТВО ВЫВОДА");if button(ui,"Обновить устройства",MUTED){self.refresh_devices();}if device_combo(ui,"Устройство воспроизведения",&self.sinks,&mut self.sink_idx){self.volume_dirty_since=Some(Instant::now());if self.output_on{self.mark_output_dirty();}}
            if !self.output_pro.enabled{ui.add_space(12.);let old_volume=self.volume;slider_card(ui,"Основная громкость",&mut self.volume,0.0..=150.0," %");if (old_volume-self.volume).abs()>0.1{self.volume_dirty_since=Some(Instant::now());}if self.volume>100.0{ui.label(RichText::new("Внимание: громкость выше 100% может перегрузить выход и повредить слух.").color(ORANGE).size(11.));}}
            ui.add_space(12.);section(ui,"ПРОФИЛЬ ЗВУКА");
            for (p,title,sub) in [(Preset::Bass,"Мощный бас","Насыщенный низ"),(Preset::Cinema,"Кинотеатр 3D","Широкая сцена"),(Preset::Game,"Игровой режим","Чётче слышны шаги"),(Preset::Crystal,"Кристальная музыка","Детальный Hi-Fi"),(Preset::Voice,"Чёткий голос","Речь и подкасты")] {if preset_button(ui,self.preset,p,title,sub){self.preset(p);}}
            if !self.output_pro.enabled{ui.add_space(12.);section(ui,"ПРОСТЫЕ РУЧНЫЕ НАСТРОЙКИ");let old_bands=self.bands;ui.horizontal_wrapped(|ui|for(i,(label,_))in BANDS.iter().enumerate(){ui.vertical(|ui|{ui.label(RichText::new(format!("{:0.0}",self.bands[i])).color(CYAN).size(11.));ui.add(egui::Slider::new(&mut self.bands[i],-12.0..=12.0).vertical().show_value(false).custom_formatter(|v,_|format!("{v:0.0} дБ")));ui.label(RichText::new(*label).size(10.).color(MUTED));});});if self.bands!=old_bands&&self.output_on{self.mark_output_dirty();}ui.add_space(10.);let old_controls=(self.bass,self.width,self.limiter);ui.horizontal(|ui|{compact_slider(ui,"Усиление баса",&mut self.bass);compact_slider(ui,"Ширина стерео",&mut self.width);compact_slider(ui,"Ограничитель",&mut self.limiter);});if old_controls!=(self.bass,self.width,self.limiter)&&self.output_on{self.mark_output_dirty();}}
            self.professional_output_ui(ui);self.user_presets_ui(ui);
        });
        ui.add_space(14.);
        ui.vertical(|ui|{ui.set_min_width(260.);section(ui,"ОБРАБОТКА ВЫХОДА");card(ui,|ui|{ui.label(RichText::new("Маршрутизация через NexoraFX").color(TEXT).strong());ui.add_space(5.);ui.label(RichText::new(if self.effects_enabled{"Потоки приложений проходят через эффекты NexoraFX и возвращаются на выбранный выход."}else{"Эффекты выключены: звук проходит без фильтров, а маршрутизация остаётся активной."}).color(MUTED).size(12.));ui.add_space(12.);let label=if self.output_on{if self.effects_enabled{"Обработка включена"}else{"Маршрутизация включена"}}else if self.effects_enabled{"Включить обработку"}else{"Включить обходной маршрут"};if big_button(ui,label,self.output_on){self.output_on=!self.output_on;if self.output_on{match self.start_output(){Ok(())=>self.notify("Выход NexoraFX включён"),Err(e)=>{self.output_on=false;self.stop_output();self.notify(e)}}}else{self.stop_output();self.notify("Обработка выхода выключена");}}});
            ui.add_space(14.);section(ui,"УРОВЕНЬ АУДИОСИГНАЛА");card(ui,|ui|{let (rect,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),160.),egui::Sense::hover());draw_spectrum(ui.painter(),rect,*self.meter_level.lock().unwrap_or_else(|e|e.into_inner()));ui.label(RichText::new(if self.output_on{"Амплитуда сигнала по статистике FFmpeg"}else{"Включите обработку для маршрутизации аудио"}).color(MUTED).size(11.));});
            ui.add_space(14.);section(ui,"СОСТОЯНИЕ");status_card(ui,if self.output_on&&self.effects_enabled{"Эффекты выхода активны"}else if self.output_on{"Маршрутизация активна без эффектов"}else{"Ожидание аудиоустройства"},self.output_on);
        });
    });
 }
 fn mic_ui(&mut self,ui:&mut egui::Ui){ui.horizontal(|ui|{
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width()*0.58,ui.available_height()),egui::Layout::top_down(egui::Align::Min),|ui|{section(ui,"УСТРОЙСТВО ВВОДА");if button(ui,"Обновить устройства",MUTED){self.refresh_devices();}if device_combo(ui,"Микрофон",&self.sources,&mut self.source_idx){self.input_gain_dirty_since=Some(Instant::now());if self.mic_on{self.stop_mic();self.toggle_mic();}}if !self.mic_pro.enabled{ui.add_space(12.);let old_gain=self.input_gain;slider_card(ui,"Уровень входа",&mut self.input_gain,0.0..=150.0," %");if (old_gain-self.input_gain).abs()>0.1{self.input_gain_dirty_since=Some(Instant::now());}if self.input_gain>100.0{ui.label(RichText::new("Внимание: вход выше 100% может перегрузить сигнал.").color(ORANGE).size(11.));}}ui.add_space(12.);section(ui,"РЕЖИМ МИКРОФОНА");
    for (mode,title,desc) in [(MicMode::Natural,"Естественный звук","Без пресетов и автоматической компрессии"),(MicMode::Studio,"Студийный голос","Шумоподавление, компрессор, деэссер и тёплая подача"),(MicMode::Radio,"Радиоведущий","Глубокий тембр и ограничитель пиков"),(MicMode::Low,"Низкий голос","Сдвиг тона вниз"),(MicMode::High,"Высокий голос","Сдвиг тона вверх"),(MicMode::Robot,"Робот","Кольцевая модуляция"),(MicMode::Echo,"Эхо и реверберация","Задержка и хвост реверберации")] {if mode_button(ui,&mut self.mic_mode,mode,title,desc){self.mic_pro.enabled=false;if self.mic_on{self.stop_mic();self.toggle_mic();}}}
    self.professional_mic_ui(ui);self.user_presets_ui(ui);
    });ui.add_space(14.);ui.vertical(|ui|{ui.set_min_width(260.);section(ui,"ЖИВОЙ ВХОД");card(ui,|ui|{ui.label(RichText::new("Микрофонный сигнал").color(TEXT).strong());ui.add_space(10.);let (r,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),18.),egui::Sense::hover());meter(ui.painter(),r,*self.meter_level.lock().unwrap_or_else(|e|e.into_inner()));ui.add_space(7.);ui.label(RichText::new(if self.mic_on{if self.effects_enabled{"Уровень контролируется аудиодвижком"}else{"Микрофон проходит без эффектов"}}else{"Включите обработку микрофона"}).color(MUTED).size(11.));});ui.add_space(12.);if big_button(ui,if self.mic_on{"Остановить микрофонный маршрут"}else if self.effects_enabled{"Включить обработку микрофона"}else{"Включить микрофон без эффектов"},self.mic_on){self.toggle_mic();}ui.label(RichText::new(if self.effects_enabled{"При включении микрофон с эффектами становится источником по умолчанию; приложения могут потребовать переподключения."}else{"При включении микрофон без эффектов становится источником по умолчанию; приложения могут потребовать переподключения."}).color(MUTED).size(10.));ui.add_space(8.);let mut monitor=self.mic_monitor;if ui.checkbox(&mut monitor,"Прослушивать обработанный микрофон").changed(){self.mic_monitor=monitor;if self.mic_on{if monitor{self.notify("Наденьте наушники: прослушивание через колонки может вызвать обратную связь.");if let Err(e)=self.start_monitor(){self.notify(e)}}else{kill(&mut self.monitor_child);}}}if self.mic_monitor{ui.label(RichText::new("Внимание: используйте наушники, чтобы избежать акустической обратной связи.").color(ORANGE).size(11.));}ui.add_space(10.);status_card(ui,if self.mic_on&&self.effects_enabled{"Микрофон обрабатывается в реальном времени"}else if self.mic_on{"Микрофон передаётся без эффектов"}else{"Микрофон не обрабатывается"},self.mic_on);});});}
 fn studio_ui(&mut self,ui:&mut egui::Ui){ui.columns(2,|cols|{
    let ui=&mut cols[0];section(ui,"ЗАПИСЬ ГОЛОСА");card(ui,|ui|{ui.horizontal(|ui|{ui.label(RichText::new("Источник").color(MUTED));ui.radio_value(&mut self.record_system,false,"Микрофон");ui.radio_value(&mut self.record_system,true,"Системный звук");});ui.add_space(7.);ui.label(RichText::new("Формат записи").color(MUTED));egui::ComboBox::from_id_salt("recformat").selected_text(if self.recorder_path.is_empty(){"WAV"}else{&self.recorder_path}).show_ui(ui,|ui|{ui.selectable_value(&mut self.recorder_path,"wav".into(),"WAV");ui.selectable_value(&mut self.recorder_path,"mp3".into(),"MP3");ui.selectable_value(&mut self.recorder_path,"flac".into(),"FLAC");});ui.add_space(10.);let seconds=self.recorder_started.map(|t|{let paused_now=self.paused_since.map(|since|since.elapsed()).unwrap_or_default();t.elapsed().saturating_sub(self.paused_total).saturating_sub(paused_now).as_secs_f32()}).unwrap_or(0.);ui.horizontal(|ui|{ui.label(RichText::new(format_time(seconds)).size(26.).monospace().color(if self.recorder.is_some(){ORANGE}else{TEXT}));ui.label(RichText::new(if self.paused{"ПАУЗА"}else if self.recorder.is_some(){"ИДЁТ ЗАПИСЬ"}else{"ГОТОВО К ЗАПИСИ"}).size(11.).color(MUTED));});let (r,_)=ui.allocate_exact_size(Vec2::new(ui.available_width(),75.),egui::Sense::hover());let history=self.meter_history.lock().unwrap_or_else(|e|e.into_inner()).clone();draw_wave(ui.painter(),r,&history);ui.add_space(7.);ui.horizontal(|ui|{if self.recorder.is_none(){let label=format!("{} Начать запись",egui_phosphor::regular::RECORD);if big_button(ui,&label,false){self.start_recording();}}else{if button(ui,if self.paused{"Продолжить"}else{"Пауза"},CYAN){self.pause_recording();}if button(ui,"Остановить",ORANGE){self.stop_recording();}}});ui.add_space(7.);ui.label(RichText::new("Файлы сохраняются в ~/Nexora/Media/Audio").color(MUTED).size(11.));});
    ui.add_space(16.);section(ui,"БЫСТРЫЕ ФИЛЬТРЫ");ui.horizontal_wrapped(|ui|{if button(ui,"Авто-вырезка тишины",PURPLE){self.process_import("тишина");}if button(ui,"Очистить голос",CYAN){self.process_import("вокал");}if button(ui,"Усилить бас",ORANGE){self.process_import("бас");}});
    let ui=&mut cols[1];section(ui,"ОБРАБОТКА ФАЙЛА");card(ui,|ui|{ui.label(RichText::new("Импорт аудио или видео для извлечения и обработки звука").color(MUTED).size(12.));ui.add_space(12.);if button(ui,"Выбрать файл",PURPLE){if let Some(path)=rfd::FileDialog::new().add_filter("Аудио и видео",&["wav","mp3","flac","ogg","m4a","mp4","mkv","webm","mov"]).pick_file(){self.imported=Some(path);self.processed=None;self.import_status.clear();}}ui.add_space(9.);ui.label(RichText::new(self.imported.as_ref().map(|p|p.display().to_string()).unwrap_or_else(||"Файл не выбран".into())).color(TEXT).size(12.));if !self.import_status.is_empty(){ui.add_space(6.);ui.label(RichText::new(&self.import_status).color(CYAN).size(11.));}});
    ui.add_space(16.);section(ui,"ЭКОСИСТЕМА NEXORA");card(ui,|ui|{ui.label(RichText::new("Передать обработанную запись в NexoraStudio").color(MUTED).size(12.));ui.add_space(10.);if button(ui,"Отправить в NexoraStudio",CYAN){let maybe=self.imported.clone();if let Some(p)=self.processed.clone().or(maybe){self.open_studio_file(&p);}else{self.open_studio_latest();}}});
 });}
 fn open_studio_file(&mut self,path:&Path){match Command::new("nexora-studio").arg(path).spawn(){Ok(_)=>self.notify("Файл открыт в NexoraStudio"),Err(_)=>self.notify("Не найдено приложение nexora-studio")}}
 fn open_studio_latest(&mut self){let base=PathBuf::from(std::env::var("HOME").unwrap_or_else(|_|".".into())).join("Nexora/Media/Audio");let file=std::fs::read_dir(base).ok().and_then(|it|it.flatten().filter_map(|e|{let m=e.metadata().ok()?;Some((m.modified().ok()?,e.path()))}).max_by_key(|x|x.0).map(|x|x.1));if let Some(p)=file{self.open_studio_file(&p)}else{self.notify("Сначала запишите или выберите аудиофайл")}}
}
fn header(ui:&mut egui::Ui,app:&mut App){
    ui.horizontal(|ui|{
        ui.vertical(|ui|{
            ui.horizontal(|ui|{
                ui.label(RichText::new("NEXORA").size(28.).strong().color(TEXT));
                ui.label(RichText::new("FX").size(28.).strong().color(CYAN));
            });
            ui.label(RichText::new("АУДИОСТУДИЯ РЕАЛЬНОГО ВРЕМЕНИ").size(10.).color(MUTED));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
            let ready=*app.update_ready.lock().unwrap_or_else(|e|e.into_inner());
            if ready{
                let label=if app.updating{format!("{} Обновление…",egui_phosphor::regular::ARROW_CLOCKWISE)}else{format!("{} Обновить NexoraFX",egui_phosphor::regular::FIRE)};
                if button(ui,&label,ORANGE)&&!app.updating{app.do_update();}
            }
            let effects_label=if app.effects_enabled{"Эффекты: ВКЛ"}else{"Эффекты: ВЫКЛ"};
            if button(ui,effects_label,if app.effects_enabled{CYAN}else{ORANGE}){app.toggle_effects();}
            let (status,color)=match(app.sinks.is_empty(),app.sources.is_empty()){
                (true,true)=>("АУДИОУСТРОЙСТВА НЕ НАЙДЕНЫ",ORANGE),
                (true,false)=>("НЕТ УСТРОЙСТВА ВЫВОДА",ORANGE),
                (false,true)=>("НЕТ МИКРОФОНА",ORANGE),
                (false,false)=>("АУДИОУСТРОЙСТВА НАЙДЕНЫ",GREEN),
            };
            ui.label(RichText::new(status).size(10.).color(color));
            ui.add_space(12.);
        });
    });
}
fn tab(ui:&mut egui::Ui,current:&mut Workspace,workspace:Workspace,icon:&str,title:&str,sub:&str){let selected=*current==workspace;let (rect,response)=ui.allocate_exact_size(Vec2::new((ui.available_width()-24.)/3.,62.),egui::Sense::click());let fill=if selected{PANEL2}else{PANEL};ui.painter().rect_filled(rect,10.,fill);if selected{ui.painter().line_segment([Pos2::new(rect.left()+12.,rect.bottom()-2.),Pos2::new(rect.right()-12.,rect.bottom()-2.)],Stroke::new(2_f32,CYAN));}let c=if selected{CYAN}else{MUTED};paint_icon(ui.painter(),Pos2::new(rect.left()+22.,rect.center().y),icon,c);ui.painter().text(Pos2::new(rect.left()+42.,rect.center().y-8.),egui::Align2::LEFT_CENTER,title,FontId::proportional(14.),if selected{TEXT}else{MUTED});ui.painter().text(Pos2::new(rect.left()+42.,rect.center().y+12.),egui::Align2::LEFT_CENTER,sub,FontId::proportional(10.),MUTED);if response.clicked(){*current=workspace;}}
fn section(ui:&mut egui::Ui,label:&str){ui.label(RichText::new(label).size(10.).strong().color(MUTED));ui.add_space(7.);}
fn card(ui:&mut egui::Ui,add:impl FnOnce(&mut egui::Ui)){egui::Frame::new().fill(PANEL).corner_radius(10).inner_margin(14.).show(ui,add);}
fn device_combo(ui:&mut egui::Ui,label:&str,devices:&[Device],selected:&mut usize)->bool{ui.label(RichText::new(label).color(MUTED).size(11.));let before=*selected;egui::ComboBox::from_id_salt(label).width(ui.available_width()).selected_text(devices.get(*selected).map(|d|d.description.clone()).unwrap_or_else(||"Устройство не найдено".into())).show_ui(ui,|ui|{for(i,d)in devices.iter().enumerate(){ui.selectable_value(selected,i,&d.description);}});before!=*selected}
fn slider_card(ui:&mut egui::Ui,label:&str,value:&mut f32,range:std::ops::RangeInclusive<f32>,suffix:&str){card(ui,|ui|{ui.horizontal(|ui|{ui.label(RichText::new(label).color(TEXT));ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|ui.label(RichText::new(format!("{:0.0}{suffix}",*value)).color(CYAN).strong()));});ui.add(egui::Slider::new(value,range).show_value(false));});}
fn compact_slider(ui:&mut egui::Ui,label:&str,value:&mut f32){ui.vertical(|ui|{ui.label(RichText::new(label).size(10.).color(MUTED));ui.add(egui::Slider::new(value,0.0..=1.0).show_value(false));});}
fn preset_button(ui:&mut egui::Ui,current:Preset,p:Preset,title:&str,sub:&str)->bool{let selected=current==p;let(r,response)=ui.allocate_exact_size(Vec2::new(ui.available_width(),43.),egui::Sense::click());ui.painter().rect_filled(r,8.0,if selected{PANEL2}else{PANEL});ui.painter().circle_filled(Pos2::new(r.left()+15.,r.center().y),4.,if selected{CYAN}else{MUTED});ui.painter().text(Pos2::new(r.left()+29.,r.center().y-6.),egui::Align2::LEFT_CENTER,title,FontId::proportional(12.),TEXT);ui.painter().text(Pos2::new(r.right()-10.,r.center().y+7.),egui::Align2::RIGHT_CENTER,sub,FontId::proportional(9.),MUTED);response.clicked()}
fn mode_button(ui:&mut egui::Ui,current:&mut MicMode,m:MicMode,title:&str,desc:&str)->bool{let selected=*current==m;let(r,response)=ui.allocate_exact_size(Vec2::new(ui.available_width(),47.),egui::Sense::click());ui.painter().rect_filled(r,8.0,if selected{PANEL2}else{PANEL});ui.painter().circle_filled(Pos2::new(r.left()+14.,r.center().y),4.,if selected{PURPLE}else{MUTED});ui.painter().text(Pos2::new(r.left()+28.,r.center().y-6.),egui::Align2::LEFT_CENTER,title,FontId::proportional(12.),TEXT);ui.painter().text(Pos2::new(r.left()+28.,r.center().y+10.),egui::Align2::LEFT_CENTER,desc,FontId::proportional(9.),MUTED);if response.clicked(){*current=m;true}else{false}}
fn big_button(ui:&mut egui::Ui,label:&str,active:bool)->bool{let(r,response)=ui.allocate_exact_size(Vec2::new(ui.available_width(),42.),egui::Sense::click());ui.painter().rect_filled(r,9.,if active{Color32::from_rgb(37,72,76)}else{Color32::from_rgb(28,112,117)});ui.painter().text(r.center(),egui::Align2::CENTER_CENTER,label,FontId::proportional(13.),TEXT);response.clicked()}
fn button(ui:&mut egui::Ui,label:&str,color:Color32)->bool{let resp=ui.add(egui::Button::new(RichText::new(label).color(TEXT)).fill(color.gamma_multiply(0.58)).stroke(Stroke::new(1_f32,color)).corner_radius(8));resp.clicked()}
fn status_card(ui:&mut egui::Ui,label:&str,active:bool){card(ui,|ui|{ui.horizontal(|ui|{ui.painter().circle_filled(ui.cursor().min+Vec2::new(4.,8.),4.,if active{GREEN}else{MUTED});ui.add_space(13.);ui.label(RichText::new(label).color(TEXT).size(11.));});});}
fn meter(p:&egui::Painter,r:Rect,level:f32){p.rect_filled(r,6.,PANEL2);let w=r.width()*level.clamp(0.,1.);p.rect_filled(Rect::from_min_size(r.min,Vec2::new(w,r.height())),6.,if level>0.82{ORANGE}else{CYAN});}
fn draw_spectrum(p:&egui::Painter,r:Rect,level:f32){p.rect_filled(r,8.,Color32::from_rgb(16,21,30));let n=36;let h=(r.height()*level.clamp(0.0,1.0)).max(1.0);for i in 0..n{let x=r.left()+r.width()*(i as f32+0.5)/n as f32;p.rect_filled(Rect::from_min_max(Pos2::new(x-2.0,r.bottom()-h),Pos2::new(x+2.0,r.bottom())),2.0,if i%4==0{PURPLE}else{CYAN});}}
fn draw_wave(p:&egui::Painter,r:Rect,history:&[f32]){p.rect_filled(r,8.,Color32::from_rgb(16,21,30));p.line_segment([Pos2::new(r.left(),r.center().y),Pos2::new(r.right(),r.center().y)],Stroke::new(1.0_f32,PANEL2));if history.len()<2{return}let start=history.len().saturating_sub(150);let data=&history[start..];let pts:Vec<Pos2>=data.iter().enumerate().map(|(i,v)|{let x=r.left()+r.width()*i as f32/(data.len()-1) as f32;let y=r.bottom()-v.clamp(0.0,1.0)*r.height();Pos2::new(x,y)}).collect();p.add(egui::Shape::line(pts,Stroke::new(1.6_f32,CYAN)));}
fn paint_icon(p:&egui::Painter,pos:Pos2,name:&str,color:Color32){let glyph=match name{"SPEAKER_HIGH"=>egui_phosphor::regular::SPEAKER_HIGH,"MICROPHONE"=>egui_phosphor::regular::MICROPHONE,_=>egui_phosphor::regular::RECORD};p.text(pos,egui::Align2::CENTER_CENTER,glyph,FontId::proportional(19.),color);}
fn professional_slider(ui:&mut egui::Ui,label:&str,value:&mut f32,range:std::ops::RangeInclusive<f32>,unit:&str,hint:&str){ui.horizontal(|ui|{ui.label(RichText::new(label).color(TEXT).size(11.));ui.add(egui::Slider::new(value,range).show_value(false));ui.label(RichText::new(format!("{:.1} {}",*value,unit)).color(CYAN).size(11.));});ui.label(RichText::new(hint).color(MUTED).size(10.));}
fn user_presets_path()->PathBuf{let base=std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).ok().or_else(||std::env::var("HOME").ok().map(|h|PathBuf::from(h).join(".config"))).unwrap_or_else(||PathBuf::from("."));base.join("nexora-fx").join("presets.json")}
fn load_user_presets()->Vec<UserPreset>{let path=user_presets_path();let Ok(meta)=std::fs::metadata(&path)else{return Vec::new()};if meta.len()>64*1024{return Vec::new()}let Ok(data)=std::fs::read(path)else{return Vec::new()};let Ok(mut presets)=serde_json::from_slice::<Vec<UserPreset>>(&data)else{return Vec::new()};presets.truncate(20);presets.retain(|p|!p.name.trim().is_empty()&&p.name.chars().count()<=40);presets}
fn save_user_presets(presets:&[UserPreset])->Result<(),String>{if presets.len()>20{return Err("Превышен лимит пресетов".into())}let path=user_presets_path();if path.exists(){let metadata=std::fs::metadata(&path).map_err(|e|e.to_string())?;if metadata.len()>64*1024{return Err("Файл пресетов превышает 64 КиБ и не перезаписан".into())}let existing=std::fs::read(&path).map_err(|e|e.to_string())?;let saved:Vec<UserPreset>=serde_json::from_slice(&existing).map_err(|_|"Файл пресетов повреждён и не перезаписан".to_string())?;if saved.len()>20||saved.iter().any(|p|p.name.trim().is_empty()||p.name.chars().count()>40){return Err("Файл пресетов содержит неподдерживаемые записи и не перезаписан".into())}}let parent=path.parent().ok_or_else(||"Не удалось определить каталог настроек".to_string())?;std::fs::create_dir_all(parent).map_err(|e|e.to_string())?;let data=serde_json::to_vec_pretty(presets).map_err(|e|e.to_string())?;if data.len()>64*1024{return Err("Файл пресетов превысил 64 КиБ".into())}let temp=parent.join(format!("presets.{}.tmp",std::process::id()));{use std::io::Write;let mut file=std::fs::File::create(&temp).map_err(|e|e.to_string())?;file.write_all(&data).map_err(|e|e.to_string())?;file.sync_all().map_err(|e|e.to_string())?;}std::fs::rename(temp,path).map_err(|e|e.to_string())}
fn get_devices()->(Vec<Device>,Vec<Device>){(devices("sinks"),devices("sources"))}
fn devices(kind:&str)->Vec<Device>{let output=Command::new("pactl").args(["list",kind,"short"]).output().ok();output.map(|o|String::from_utf8_lossy(&o.stdout).lines().filter_map(|l|{let mut p=l.split_whitespace();let _index=p.next()?;let name=p.next()?.to_string();if name.ends_with(".monitor")||name.starts_with("nexorafx_"){return None}let desc=name.replace(&['.','_'][..]," ");Some(Device{name,description:desc})}).collect()).unwrap_or_default()}
fn default_device_name(kind:&str)->Option<String>{let command=match kind{"sink"=>"get-default-sink","source"=>"get-default-source",_=>return None};let output=Command::new("pactl").arg(command).output().ok()?;if !output.status.success(){return None}let name=String::from_utf8_lossy(&output.stdout).trim().to_string();if name.is_empty(){None}else{Some(name)}}
fn volume_control_sink<'a>(selected:&'a str,system_default:Option<&'a str>)->&'a str{if system_default==Some("nexorafx_output"){"nexorafx_output"}else{selected}}
fn sink_volume_percent(sink:&str)->Option<f32>{let output=Command::new("pactl").args(["get-sink-volume",sink]).output().ok()?;if !output.status.success(){return None}parse_sink_volume_percent(&String::from_utf8_lossy(&output.stdout))}
fn parse_sink_volume_percent(text:&str)->Option<f32>{let values:Vec<f32>=text.split('/').filter_map(|part|part.trim().split_whitespace().next()?.strip_suffix('%')?.parse::<f32>().ok()).filter(|value|value.is_finite()).collect();if values.is_empty(){None}else{Some(values.iter().sum::<f32>()/values.len() as f32)}}
#[cfg(test)]
mod volume_tests{use super::{parse_sink_volume_percent,volume_control_sink};#[test]fn parses_mono_volume(){assert_eq!(parse_sink_volume_percent("Volume: mono: 65536 / 72% / -8.00 dB"),Some(72.0));}#[test]fn averages_stereo_channels(){assert_eq!(parse_sink_volume_percent("Volume: front-left: 65536 / 80% / -5.00 dB, front-right: 65536 / 60% / -10.00 dB"),Some(70.0));}#[test]fn rejects_missing_or_invalid_percentages(){assert_eq!(parse_sink_volume_percent("Volume: unknown"),None);assert_eq!(parse_sink_volume_percent("Volume: mono: NaN%"),None);}#[test]fn system_volume_tracks_virtual_default_sink(){assert_eq!(volume_control_sink("alsa_output.usb",Some("nexorafx_output")),"nexorafx_output");}#[test]fn system_volume_tracks_selected_physical_sink_otherwise(){assert_eq!(volume_control_sink("alsa_output.usb",Some("alsa_output.pci")),"alsa_output.usb");assert_eq!(volume_control_sink("alsa_output.usb",None),"alsa_output.usb");}}
fn device_index(devices:&[Device],preferred:Option<&str>,system_default:Option<&str>)->usize{preferred.and_then(|name|devices.iter().position(|d|d.name==name)).or_else(||system_default.and_then(|name|devices.iter().position(|d|d.name==name))).unwrap_or(0)}
fn install_binary_atomically(source:&Path,dest:&Path)->Result<(),String>{let parent=dest.parent().ok_or_else(||"Не удалось определить каталог установки".to_string())?;std::fs::create_dir_all(parent).map_err(|e|e.to_string())?;let staged=parent.join(format!(".nexora-fx.{}.tmp",std::process::id()));let result:Result<(),String>=(||{std::fs::copy(source,&staged).map_err(|e|e.to_string())?;std::fs::rename(&staged,dest).map_err(|e|e.to_string())?;Ok(())})();if result.is_err(){let _=std::fs::remove_file(staged);}result}
fn run_at(dir:&Path,cmd:&str,args:&[&str],cancel:&std::sync::atomic::AtomicBool)->Result<(),String>{use std::os::unix::process::CommandExt;let mut command=Command::new(cmd);command.args(args).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);let mut child=command.spawn().map_err(|e|format!("{cmd}: {e}"))?;loop{if cancel.load(std::sync::atomic::Ordering::Acquire){kill_process_group(&mut child);return Err("Операция отменена при закрытии приложения".into());}match child.try_wait(){Ok(Some(s)) if s.success()=>return Ok(()),Ok(Some(s))=>return Err(format!("{cmd} завершился с кодом {}",s.code().unwrap_or(-1))),Err(e)=>{kill_process_group(&mut child);return Err(format!("{cmd}: {e}"));},_=>std::thread::sleep(Duration::from_millis(100))}}}
fn git_fetch_bounded(root:&Path,cancel:&std::sync::atomic::AtomicBool)->Result<(),String>{use std::os::unix::process::CommandExt;let mut command=Command::new("git");command.args(["fetch","origin"]).current_dir(root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);let mut child=command.spawn().map_err(|e|e.to_string())?;let deadline=Instant::now()+Duration::from_secs(20);loop{if cancel.load(std::sync::atomic::Ordering::Acquire)||Instant::now()>=deadline{kill_process_group(&mut child);return Err("Проверка обновлений отменена или превышен лимит ожидания".into());}match child.try_wait(){Ok(Some(status))=>return if status.success(){Ok(())}else{Err("git fetch завершился с ошибкой".into())},Err(e)=>{kill_process_group(&mut child);return Err(e.to_string());},_=>std::thread::sleep(Duration::from_millis(200))}}}
fn kill_process_group(child:&mut Child){unsafe{libc::kill(-(child.id() as i32),libc::SIGKILL);}let _=child.wait();}
fn run(cmd:&str,args:&[&str])->Result<(),String>{let out=Command::new(cmd).args(args).output().map_err(|e|format!("{cmd}: {e}"))?;if out.status.success(){Ok(())}else{Err(String::from_utf8_lossy(&out.stderr).trim().to_string())}}
fn move_sink_inputs(target:&str){if let Ok(out)=Command::new("pactl").args(["list","short","sink-inputs"]).output(){for line in String::from_utf8_lossy(&out.stdout).lines(){if let Some(id)=line.split_whitespace().next(){let _=run_quiet("pactl", &["move-sink-input",id,target]);}}}}
fn internal_sink_indices()->Result<Vec<String>,String>{let out=Command::new("pactl").args(["list","short","sinks"]).output().map_err(|e|e.to_string())?;if !out.status.success(){return Err(String::from_utf8_lossy(&out.stderr).trim().to_string())}Ok(String::from_utf8_lossy(&out.stdout).lines().filter_map(|line|{let mut fields=line.split_whitespace();let id=fields.next()?;let name=fields.next()?;name.starts_with("nexorafx_").then(||id.to_string())}).collect())}
fn sink_input_routes()->Result<Vec<(u32,String,Option<u32>)>,String>{let out=Command::new("pactl").args(["list","sink-inputs"]).output().map_err(|e|e.to_string())?;if !out.status.success(){return Err(String::from_utf8_lossy(&out.stderr).trim().to_string())}Ok(parse_sink_input_routes(&String::from_utf8_lossy(&out.stdout)))}
fn parse_sink_input_routes(text:&str)->Vec<(u32,String,Option<u32>)>{let mut routes=Vec::new();let mut current:Option<(u32,Option<String>,Option<u32>)>=None;for line in text.lines(){let line=line.trim();if let Some(id)=line.strip_prefix("Sink Input #"){if let Some((input,Some(sink),pid))=current.take(){routes.push((input,sink,pid));}current=id.parse::<u32>().ok().map(|id|(id,None,None));continue}let Some((_,sink,pid))=current.as_mut()else{continue};if let Some(value)=line.strip_prefix("Sink: "){*sink=value.split_whitespace().next().map(str::to_string);}else if let Some(value)=line.strip_prefix("application.process.id = "){*pid=value.trim().trim_matches('"').parse::<u32>().ok();}}if let Some((input,Some(sink),pid))=current{routes.push((input,sink,pid));}routes}
fn sink_input_route(id:u32)->Option<(String,Option<u32>)>{sink_input_routes().ok()?.into_iter().find(|(input,_,_)|*input==id).map(|(_,sink,pid)|(sink,pid))}
fn move_user_sink_inputs(target:&str,excluded_pid:Option<u32>)->Result<(),String>{let internal=internal_sink_indices()?;for(id,sink,pid)in sink_input_routes()?{if internal.contains(&sink)||pid==excluded_pid{continue}let _=run_quiet("pactl", &["move-sink-input",&id.to_string(),target]);}Ok(())}
fn move_sink_inputs_from(source:&str,target:&str){let source_id=Command::new("pactl").args(["list","short","sinks"]).output().ok().and_then(|out|String::from_utf8_lossy(&out.stdout).lines().find_map(|line|{let mut fields=line.split_whitespace();let id=fields.next()?;let name=fields.next()?;(name==source).then(||id.to_string())}));let Some(source_id)=source_id else{return};if let Ok(routes)=sink_input_routes(){for(id,sink,_)in routes{if sink==source_id{let _=run_quiet("pactl", &["move-sink-input",&id.to_string(),target]);}}}}
fn parse_new_sink_input_event(line:&str)->Option<u32>{line.split_once("Event 'new' on sink-input #")?.1.split_whitespace().next()?.parse().ok()}
fn run_quiet(cmd:&str,args:&[&str])->Result<(),String>{let status=Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map_err(|e|e.to_string())?;if status.success(){Ok(())}else{Err(format!("{cmd} завершился с кодом {}",status.code().unwrap_or(-1)))}}
fn find_update_repo()->Option<PathBuf>{let mut candidates=Vec::new();if let Ok(v)=std::env::var("NEXORAFX_SOURCE"){candidates.push(PathBuf::from(v));}if let Ok(v)=std::env::current_dir(){candidates.push(v);}candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));if let Ok(home)=std::env::var("HOME"){candidates.push(PathBuf::from(home).join("Nexora/Source/NexoraFX"));}candidates.into_iter().find(|p|p.join(".git").exists())}
fn with_meter(filters:&str)->String{if filters.is_empty(){"astats=metadata=1:reset=1,ametadata=print:key=lavfi.astats.Overall.RMS_level".into()}else{format!("{filters},astats=metadata=1:reset=1,ametadata=print:key=lavfi.astats.Overall.RMS_level")}}
fn spawn_meter(cmd:&str,args:&[&str],level:Arc<Mutex<f32>>,history:Arc<Mutex<Vec<f32>>>,track_history:bool)->Result<Child,String>{let mut child=Command::new(cmd).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e|format!("{cmd}: {e}"))?;if let Some(stderr)=child.stderr.take(){std::thread::spawn(move||{use std::io::BufRead;for line in std::io::BufReader::new(stderr).lines().flatten(){if let Some(raw)=line.split("lavfi.astats.Overall.RMS_level=").nth(1){if let Ok(db)=raw.trim().parse::<f32>(){let value=if db.is_finite(){((db+60.0)/60.0).clamp(0.0,1.0)}else{0.0};if let Ok(mut v)=level.lock(){*v=value;}if track_history{if let Ok(mut h)=history.lock(){if h.len()>=600{h.remove(0);}h.push(value);}}}}}});}Ok(child)}
fn reap(child:&mut Option<Child>)->Option<bool>{let status=match child.as_mut(){Some(c)=>match c.try_wait(){Ok(Some(status))=>Some(status.success()),Err(_)=>{let _=c.kill();let _=c.wait();Some(false)},_=>None},None=>None};if status.is_some(){child.take();}status}
fn spawn(cmd:&str,args:&[&str])->Result<Child,String>{Command::new(cmd).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e|format!("{cmd}: {e}"))}
fn kill(child:&mut Option<Child>){if let Some(mut c)=child.take(){if let Some(mut input)=c.stdin.take(){use std::io::Write;let _=input.write_all(b"q\n");}for _ in 0..10{if c.try_wait().ok().flatten().is_some(){return}std::thread::sleep(Duration::from_millis(20));}let _=c.kill();let _=c.wait();}}
fn finish_recording(child:&mut Option<Child>)->bool{let Some(mut process)=child.take()else{return false};if let Some(mut input)=process.stdin.take(){use std::io::Write;let _=input.write_all(b"q\n");}for _ in 0..100{match process.try_wait(){Ok(Some(status))=>return status.success(),Err(_)=>break,_=>std::thread::sleep(Duration::from_millis(20))}}let _=process.kill();let _=process.wait();false}
fn ensure_null_sink(name:&str)->Result<(),String>{let known=Command::new("pactl").args(["list","short","sinks"]).output().ok().map(|o|String::from_utf8_lossy(&o.stdout).lines().any(|line|line.split_whitespace().nth(1)==Some(name))).unwrap_or(false);if !known{run("pactl", &["load-module","module-null-sink",&format!("sink_name={name}"),"sink_properties=device.description=NexoraFX"])?;}let _=run_quiet("pactl", &["update-sink-proplist",name,"device.description='NexoraFX — обработанный выход' device.class=filter priority.session=0 node.virtual=true"]);Ok(())}
fn mic_filters(mode:MicMode,eq:&str,pro:Option<&MicPro>)->String{if let Some(p)=pro{let mut f=Vec::new();match mode{MicMode::Natural=>{},MicMode::Studio=>f.push("highpass=f=75,equalizer=f=180:width_type=o:width=1:g=2".into()),MicMode::Radio=>f.push("highpass=f=65,bass=g=5:f=110:w=0.7".into()),MicMode::Low=>f.push("asetrate=44100*0.82,aresample=44100,atempo=1.22".into()),MicMode::High=>f.push("asetrate=44100*1.2,aresample=44100,atempo=0.833".into()),MicMode::Robot=>f.push("afftfilt=real='hypot(re,im)':imag='0'".into()),MicMode::Echo=>f.push("aecho=0.8:0.88:60:0.35".into())}if p.noise_enabled{f.push(format!("afftdn=nf=-{:.1}",p.noise_db));}if p.gate_enabled{f.push(gate_filter(p.gate_threshold_db,p.gate_range_db,p.gate_attack_ms,p.gate_release_ms));}if p.eq_enabled{for(i,(_,hz))in BANDS.iter().enumerate(){let gain=p.bands[i];if gain.abs()>0.05{f.push(format!("equalizer=f={hz}:width_type=o:width=1:g={gain:.2}"));}}}if p.compressor_enabled{f.push(compressor_filter(p.threshold_db,p.ratio,p.attack_ms,p.release_ms));}if p.deesser_enabled{f.push(format!("deesser=i={:.2}:m=0.5:f={:.2}",p.deesser_intensity/100.0,p.deesser_band_percent/100.0));}if p.limiter_enabled{f.push(limiter_filter(p.ceiling_db));}f.join(",")}else{let base=match mode{MicMode::Natural=>String::new(),MicMode::Studio=>"afftdn=nf=-35,acompressor=threshold=0.20:ratio=2:attack=20:release=300,deesser=i=0.25:m=0.5:f=0.5,highpass=f=75,equalizer=f=180:width_type=o:width=1:g=2".to_string(),MicMode::Radio=>"highpass=f=65,bass=g=5:f=110:w=0.7,acompressor=threshold=0.12:ratio=3:attack=15:release=300,alimiter=limit=0.92:attack=5:release=250:level=disabled".into(),MicMode::Low=>"asetrate=44100*0.82,aresample=44100,atempo=1.22".into(),MicMode::High=>"asetrate=44100*1.2,aresample=44100,atempo=0.833".into(),MicMode::Robot=>"afftfilt=real='hypot(re,im)':imag='0'".into(),MicMode::Echo=>"aecho=0.8:0.88:60:0.35".into()};if eq.is_empty(){base}else if base.is_empty(){eq.to_string()}else{format!("{base},{eq}")}}}
fn compressor_filter(threshold_db:f32,ratio:f32,attack_ms:f32,release_ms:f32)->String{let threshold=10.0_f32.powf(threshold_db/20.0);format!("acompressor=threshold={threshold:.5}:ratio={ratio:.2}:attack={attack_ms:.1}:release={release_ms:.1}")}
fn gate_filter(threshold_db:f32,range_db:f32,attack_ms:f32,release_ms:f32)->String{let threshold=10.0_f32.powf(threshold_db/20.0);let range=10.0_f32.powf(range_db/20.0);format!("agate=threshold={threshold:.6}:range={range:.6}:attack={attack_ms:.1}:release={release_ms:.1}")}
fn crossfeed_filter(strength_pct:f32,range_pct:f32)->String{format!("crossfeed=strength={:.2}:range={:.2}:slope=0.50:level_in=0.90:level_out=1.00",strength_pct/100.0,range_pct/100.0)}
fn crystalizer_filter(intensity_pct:f32)->String{format!("crystalizer=i={:.2}:c=0",intensity_pct/10.0)}
fn limiter_filter(ceiling_db:f32)->String{let ceiling=10.0_f32.powf(ceiling_db/20.0);format!("alimiter=limit={ceiling:.5}:attack=5:release=250:level=disabled")}

fn system_recording_source(output_on:bool,default_sink:Option<&str>,selected_sink:Option<&str>)->Option<String>{if output_on{Some("nexorafx_output.monitor".into())}else{default_sink.or(selected_sink).map(|sink|format!("{sink}.monitor"))}}
fn stale_route_targets(default_sink:Option<&str>,sinks:&[Device],default_source:Option<&str>,sources:&[Device])->(Option<String>,Option<String>){let sink=if default_sink==Some("nexorafx_output"){sinks.first().map(|d|d.name.clone())}else{None};let source=if default_source==Some("nexorafx_mic.monitor"){sources.first().map(|d|d.name.clone())}else{None};(sink,source)}
fn non_overwriting_path(path:&Path)->PathBuf{if !path.exists(){return path.to_path_buf()}let parent=path.parent().unwrap_or_else(||Path::new("."));let stem=path.file_stem().unwrap_or_default().to_string_lossy();let extension=path.extension().map(|e|format!(".{}",e.to_string_lossy())).unwrap_or_default();for index in 2u32..=u32::MAX{let candidate=parent.join(format!("{stem} ({index}){extension}"));if !candidate.exists(){return candidate}}path.to_path_buf()}
fn format_time(sec:f32)->String{let tenths=(sec.max(0.)*10.) as u64;format!("{:02}:{:02}.{}",tenths/600,(tenths/10)%60,tenths%10)}
fn chrono_free_timestamp()->String{use std::time::{SystemTime,UNIX_EPOCH};SystemTime::now().duration_since(UNIX_EPOCH).map(|d|d.as_secs().to_string()).unwrap_or_else(|_|"audio".into())}
fn setup_fonts(ctx:&egui::Context){let mut fonts=egui::FontDefinitions::default();let path=["/usr/share/fonts/noto/NotoSans-Regular.ttf","/usr/share/fonts/TTF/DejaVuSans.ttf"].iter().find(|p|Path::new(p).exists());if let Some(path)=path{if let Ok(bytes)=std::fs::read(path){fonts.font_data.insert("nexora_cyrillic".into(),Arc::new(FontData::from_owned(bytes)));fonts.families.entry(FontFamily::Proportional).or_default().insert(0,"nexora_cyrillic".into());}}
    egui_phosphor::add_to_fonts(&mut fonts,egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
}
#[cfg(test)]
mod tests {
    use super::*;

    fn device(name:&str)->Device { Device{name:name.into(),description:name.into()} }

    #[test]
    fn device_selection_prefers_previous_device_then_system_default(){
        let list=vec![device("usb-dock"),device("headphones"),device("hdmi")];
        assert_eq!(device_index(&list,Some("headphones"),Some("hdmi")),1);
        assert_eq!(device_index(&list,Some("removed"),Some("hdmi")),2);
        assert_eq!(device_index(&list,None,None),0);
    }

    #[test]
    fn natural_microphone_mode_has_no_builtin_processing(){
        assert!(mic_filters(MicMode::Natural,"",None).is_empty());
    }

    #[test]
    fn natural_mode_appends_manual_filter_without_leading_separator(){
        assert_eq!(mic_filters(MicMode::Natural,"equalizer=f=1000:g=2",None),"equalizer=f=1000:g=2");
    }

    #[test]
    fn loaded_profile_values_are_bounded(){
        let mut profile=MicPro::default();
        profile.bands[0]=99.0;
        profile.deesser_intensity=-5.0;
        profile.gate_threshold_db=-100.0;
        profile.gate_range_db=-100.0;
        profile.gate_attack_ms=0.0;
        profile.gate_release_ms=2000.0;
        profile.sanitize();
        assert_eq!(profile.bands[0],12.0);
        assert_eq!(profile.deesser_intensity,0.0);
        assert_eq!(profile.gate_threshold_db,-60.0);
        assert_eq!(profile.gate_range_db,-80.0);
        assert_eq!(profile.gate_attack_ms,1.0);
        assert_eq!(profile.gate_release_ms,1000.0);
    }

    #[test]
    fn microphone_gate_is_opt_in_and_uses_linear_ffmpeg_values(){
        let mut profile=MicPro::default();
        assert!(!mic_filters(MicMode::Natural,"",Some(&profile)).contains("agate="));
        profile.gate_enabled=true;
        let chain=mic_filters(MicMode::Natural,"",Some(&profile));
        assert!(chain.contains("agate=threshold=0.005623:range=0.001778:attack=5.0:release=180.0"));
    }

    #[test]
    fn pulse_router_only_handles_new_sink_inputs_and_reads_origin(){
        assert_eq!(parse_new_sink_input_event("Event 'new' on sink-input #17"),Some(17));
        assert_eq!(parse_new_sink_input_event("Event 'change' on sink-input #17"),None);
        let routes=parse_sink_input_routes("Sink Input #17\n    Sink: 4\n    Properties:\n        application.process.id = \"9021\"\nSink Input #18\n    Sink: 6\n");
        assert_eq!(routes,vec![(17,"4".into(),Some(9021)),(18,"6".into(),None)]);
    }

    #[test]
    fn stale_nexora_audio_routes_fall_back_to_real_devices(){
        let sinks=vec![device("speakers")];
        let sources=vec![device("microphone")];
        assert_eq!(stale_route_targets(Some("nexorafx_output"),&sinks,Some("nexorafx_mic.monitor"),&sources),(Some("speakers".into()),Some("microphone".into())));
        assert_eq!(stale_route_targets(Some("speakers"),&sinks,Some("microphone"),&sources),(None,None));
    }

    #[test]
    fn system_recording_uses_a_concrete_sink_monitor(){
        assert_eq!(system_recording_source(true,None,Some("headphones")).as_deref(),Some("nexorafx_output.monitor"));
        assert_eq!(system_recording_source(false,Some("speakers"),Some("headphones")).as_deref(),Some("speakers.monitor"));
        assert_eq!(system_recording_source(false,None,Some("headphones")).as_deref(),Some("headphones.monitor"));
        assert_eq!(system_recording_source(false,None,None),None);
    }

    #[test]
    fn binary_update_stages_then_replaces_destination(){
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir=std::env::temp_dir().join(format!("nexorafx-install-test-{}-{nonce}",std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source=dir.join("built-binary");let dest=dir.join("installed-binary");
        std::fs::write(&source,b"new binary").unwrap();std::fs::write(&dest,b"old running binary").unwrap();
        install_binary_atomically(&source,&dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(),b"new binary");
        assert_eq!(std::fs::read(&source).unwrap(),b"new binary");
        let _=std::fs::remove_dir_all(dir);
    }

    #[test]
    fn generated_audio_paths_do_not_replace_existing_files(){
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir=std::env::temp_dir().join(format!("nexorafx-path-test-{}-{nonce}",std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let original=dir.join("Запись.wav");
        std::fs::write(&original,b"keep").unwrap();
        let second=non_overwriting_path(&original);
        assert!(second.ends_with("Запись (2).wav"));
        std::fs::write(&second,b"keep too").unwrap();
        let third=non_overwriting_path(&original);
        assert!(third.ends_with("Запись (3).wav"));
        assert_eq!(std::fs::read(&original).unwrap().as_slice(),b"keep");
        let _=std::fs::remove_dir_all(dir);
    }

    #[test]
    fn crossfeed_values_are_bounded_and_render_as_ffmpeg_percentages(){
        let mut profile=OutputPro::default();
        profile.crossfeed_strength_pct=120.0;profile.crossfeed_range_pct=-5.0;profile.sanitize();
        assert_eq!(profile.crossfeed_strength_pct,100.0);assert_eq!(profile.crossfeed_range_pct,0.0);
        assert_eq!(crossfeed_filter(20.0,50.0),"crossfeed=strength=0.20:range=0.50:slope=0.50:level_in=0.90:level_out=1.00");
        let older:OutputPro=serde_json::from_str("{\"enabled\":true,\"eq_enabled\":true}").unwrap();
        assert!(!older.crossfeed_enabled);
        assert_eq!(older.crossfeed_strength_pct,20.0);
    }

    #[test]
    fn crystalizer_is_optional_bounded_and_uses_non_clipping_mode(){
        let mut profile=OutputPro::default();
        profile.crystalizer_intensity_pct=150.0;profile.sanitize();
        assert_eq!(profile.crystalizer_intensity_pct,100.0);
        assert!(!profile.crystalizer_enabled);
        assert_eq!(crystalizer_filter(20.0),"crystalizer=i=2.00:c=0");
        assert_eq!(crystalizer_filter(-50.0),"crystalizer=i=-5.00:c=0");
        let older:OutputPro=serde_json::from_str("{\"enabled\":true,\"eq_enabled\":true}").unwrap();
        assert!(!older.crystalizer_enabled);
        assert_eq!(older.crystalizer_intensity_pct,20.0);
    }

    #[test]
    fn older_microphone_profiles_default_new_gate_fields_safely(){
        let profile:MicPro=serde_json::from_str("{\"enabled\":true,\"noise_enabled\":true}").unwrap();
        assert!(!profile.gate_enabled);
        assert_eq!(profile.gate_threshold_db,-45.0);
        assert_eq!(profile.gate_range_db,-55.0);
    }

    #[test]
    fn saved_preset_round_trips_through_json(){
        let preset=UserPreset{name:"Тест".into(),output:OutputPro::default(),microphone:MicPro::default(),output_volume:100.0,microphone_gain:100.0};
        let encoded=serde_json::to_string(&preset).unwrap();
        let decoded:UserPreset=serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.name,"Тест");
        assert_eq!(decoded.output_volume,100.0);
    }
}

fn main()->eframe::Result{let options=eframe::NativeOptions{viewport:egui::ViewportBuilder::default().with_app_id("nexora-fx").with_title("NexoraFX — аудиостудия").with_inner_size([1180.,820.]).with_min_inner_size([900.,650.]),..Default::default()};eframe::run_native("NexoraFX — аудиостудия",options,Box::new(|cc|{setup_fonts(&cc.egui_ctx);cc.egui_ctx.set_visuals(egui::Visuals::dark());Ok(Box::new(App::default()))}))}
