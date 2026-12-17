//! Separate authoring window; normal scene save, play and undo never flatten link records.
use redox_editor_scene::linked_preview::LinkedAuthoring;
use redox_reflect::TypeRegistry;

#[derive(Default)]
pub(super) struct LinkedScenesWindow {
    pub(super) open: bool,
    path: String,
    edit_x: f32,
    sibling_source: String,
    message: Option<String>,
    session: Option<LinkedAuthoring>,
    selected: usize,
    pub(super) preview_requested: bool,
    pub(super) follow_edits: bool,
    pub(super) preview_texture: Option<egui::TextureId>,
    #[cfg(test)]
    controls: [Option<egui::Rect>; 9],
}

impl LinkedScenesWindow {
    pub(super) fn render_snapshot(
        &self, host:&mut crate::render_host::RenderHost,
        camera:&redox_editor_viewport::EditorCamera,
        assets:Option<&redox_asset::AssetRegistry>,
        assets_root:Option<&std::path::Path>,
    ) -> bool {
        let Some(session)=self.session.as_ref() else { return false; };
        let world=session.preview();
        let mut draws=crate::render_entities::collect_editor_viewport_draws(world);
        if let Some(assets)=assets {
            crate::render_entities::resolve_project_draws(&mut draws,assets);
        }
        // Transform-only groups have no visible mesh; do not draw editor proxies here.
        draws.retain(|d| d.mesh_ref.is_some() || d.mesh_path.is_some());
        host.render(camera,&draws,None,redox_editor_viewport::ViewportShading::Unlit,
            assets_root,None,Some(world));
        true
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, registry: &std::sync::Arc<parking_lot::Mutex<TypeRegistry>>) {
        if !self.open { return; }
        egui::Window::new("Linked Scene Overrides").open(&mut self.open).show(ctx, |ui| {
            ui.label("Open a .linked.ron document. This window edits link records, not the current scene.");
            ui.horizontal(|ui| {
                ui.text_edit_singleline(&mut self.path);
                let open=ui.add_enabled(!self.session.as_ref().is_some_and(LinkedAuthoring::dirty), egui::Button::new("Open link document"));
                #[cfg(test)] { self.controls[0]=Some(open.rect); }
                if open.clicked() {
                    match LinkedAuthoring::open(std::path::Path::new(self.path.trim()), &registry.lock()) {
                        Ok(session) => {
                            self.session=Some(session);
                            self.preview_requested=self.follow_edits;
                            self.selected=0;
                            self.edit_x=0.0;
                            self.message=None;
                        }
                        Err(error) => self.message=Some(error.to_string()),
                    }
                }
            });
            if let Some(session)=self.session.as_mut() {
                let before=session.preview_revision();
                let refresh=ui.button("Capture linked 3D preview");
                #[cfg(test)] { self.controls[7]=Some(refresh.rect); }
                if refresh.clicked() { self.preview_requested=true; self.follow_edits=true; }
                let reload=ui.button("Refresh linked sources");
                #[cfg(test)] { self.controls[8]=Some(reload.rect); }
                if reload.clicked() {
                    self.message=session.refresh_sources(&registry.lock()).err().map(|error| error.to_string());
                }
                if let Some(texture)=self.preview_texture {
                    ui.image((texture,egui::vec2(320.,240.)));
                    ui.label("Read-only · refreshes after edits · capture to update camera");
                }
                ui.label(if session.dirty() {"Unsaved link overrides"} else {"Saved link overrides"});
                for (index, link) in session.instances().iter().enumerate() {
                    if ui.selectable_label(index==self.selected,format!("{} · {} · {:?}",index+1,link.source,link.root_translation)).clicked() {
                        self.selected=index;
                        self.edit_x=link.root_translation.map_or(0.0,|t| t[0]);
                    }
                }
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.sibling_source)
                        .hint_text("Sibling .scene.ron"));
                    let add=ui.button("Add linked instance");
                    #[cfg(test)] { self.controls[5]=Some(add.rect); }
                    if add.clicked() {
                        match session.add_instance(self.sibling_source.trim(), &registry.lock()) {
                            Ok(index) => {
                                self.selected=index;
                                self.edit_x=0.0;
                                self.message=None;
                            }
                            Err(error) => self.message=Some(error.to_string()),
                        }
                    }
                    let remove=ui.add_enabled(self.selected<session.instances().len(),
                        egui::Button::new("Remove selected instance"));
                    #[cfg(test)] { self.controls[6]=Some(remove.rect); }
                    if remove.clicked() {
                        match session.remove_instance(self.selected,&registry.lock()) {
                            Ok(()) => {
                                self.selected=self.selected.min(session.instances().len().saturating_sub(1));
                                self.edit_x=session.instances().get(self.selected).and_then(|i|i.root_translation).map_or(0.0,|t|t[0]);
                                self.message=None;
                            }
                            Err(error) => self.message=Some(error.to_string()),
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.edit_x).prefix("Root X: "));
                    let action=ui.button("Set root X");
                    #[cfg(test)] { self.controls[1]=Some(action.rect); }
                    if action.clicked() {
                        let outcome=match session.instances().get(self.selected).and_then(|link| link.root_translation) {
                            Some([_,y,z]) => session.set_root_translation(self.selected,Some([self.edit_x,y,z]),&registry.lock()),
                            None => session.set_root_x(self.selected,self.edit_x,&registry.lock()),
                        };
                        self.message=outcome.err().map(|error| error.to_string());
                    }
                    if ui.button("Clear root override").clicked() {
                        self.message=session.set_root_translation(self.selected,None,&registry.lock()).err().map(|e|e.to_string());
                    }
                });
                ui.horizontal(|ui| {
                    let action=ui.button("Undo link edit");
                    #[cfg(test)] { self.controls[2]=Some(action.rect); }
                    if action.clicked() {
                        match session.undo(&registry.lock()) {
                            Ok(true) => {
                                self.selected=self.selected.min(session.instances().len().saturating_sub(1));
                                self.edit_x=session.instances().get(self.selected).and_then(|i|i.root_translation).map_or(0.0,|t|t[0]);
                                self.message=None;
                            }
                            Ok(false) => {}
                            Err(error) => self.message=Some(error.to_string()),
                        }
                    }
                    let action=ui.button("Redo link edit");
                    #[cfg(test)] { self.controls[3]=Some(action.rect); }
                    if action.clicked() {
                        match session.redo(&registry.lock()) {
                            Ok(true) => {
                                self.selected=self.selected.min(session.instances().len().saturating_sub(1));
                                self.edit_x=session.instances().get(self.selected).and_then(|i|i.root_translation).map_or(0.0,|t|t[0]);
                                self.message=None;
                            }
                            Ok(false) => {}
                            Err(error) => self.message=Some(error.to_string()),
                        }
                    }
                    let action=ui.button("Save link document");
                    #[cfg(test)] { self.controls[4]=Some(action.rect); }
                    if action.clicked() {
                        self.message=session.save(&registry.lock()).err().map(|e|e.to_string());
                    }
                });
                if self.follow_edits && session.preview_revision()!=before {
                    self.preview_requested=true;
                }
            }
            if let Some(message)=&self.message { ui.colored_label(egui::Color32::LIGHT_RED,message); }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use redox_editor_scene::{SceneDocument, register_scene_components, linked_preview::{LinkedPreview,LinkedPreviewInstance}};
    use redox_scene::EntityGuid;
    use redox_math::{Transform,Vec3};

    #[test]
    fn linked_editor_buttons_save_only_override_after_undo_and_redo() {
        let dir=std::env::temp_dir().join(format!("redox-linked-window-{}",std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let scene=dir.join("Source.scene.ron");
        let file=dir.join("Test.linked.ron");
        let mut types=TypeRegistry::new();
        register_scene_components(&mut types);
        let registry=std::sync::Arc::new(parking_lot::Mutex::new(types));
        let mut world=redox_ecs::World::new();
        let root=world.spawn();
        world.add_component(root, EntityGuid(1));
        let part=world.spawn();
        world.add_component(part,EntityGuid(2));
        world.add_component(part,Transform::from_translation(Vec3::X));
        redox_ecs::set_parent(&mut world,part,root);
        world.add_component(root, Transform::from_translation(Vec3::new(0.,2.,3.)));
        SceneDocument::new("Source").save_as(&scene,&registry.lock(),&mut world).unwrap();
        let glb=dir.join("Part.glb");
        std::fs::write(&glb,include_bytes!("../../../redox_asset/tests/data/two_material_duplicate.glb")).unwrap();
        crate::render_entities::stamp_mesh_ref(&mut world,part,&glb);
        world.add_component(part,redox_render::systems::MeshHandle::default());
        SceneDocument::new("Linked geometry").save_as(&scene,&registry.lock(),&mut world).unwrap();
        let source_bytes=std::fs::read(&scene).unwrap();
        let input=LinkedPreview {instances:[10,20].into_iter().map(|n| LinkedPreviewInstance {
            source:"Source.scene.ron".into(), actors:vec![(EntityGuid(1),EntityGuid(n)),(EntityGuid(2),EntityGuid(n+1))], root_translation:None,
        }).collect()};
        std::fs::write(&file,ron::to_string(&input).unwrap()).unwrap();
        let ctx=egui::Context::default();
        let mut window=LinkedScenesWindow {open:true,path:file.to_string_lossy().into(),..Default::default()};
        let frame=|window:&mut LinkedScenesWindow,events| {
            let mut output=ctx.run_ui(egui::RawInput {events,screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(850.,600.))),..Default::default()},
                |ui| window.show(ui.ctx(),&registry));
            output.textures_delta.clear();
        };
        let click=|window:&mut LinkedScenesWindow,index:usize| {
            frame(window,vec![]);
            frame(window,vec![]);
            let pos=window.controls[index].unwrap().center();
            for pressed in [true,false] {
                frame(window,vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton {
                    pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE,
                }]);
            }
        };
        click(&mut window,0);
        let assets=redox_asset::AssetRegistry::scan(&dir).unwrap().0;
        let mut gpu=if std::env::var_os("REDOX_LINKED_GPU").is_some() {
            let mut desc=wgpu::InstanceDescriptor::new_without_display_handle();
            desc.backends=wgpu::Backends::VULKAN;
            let instance=wgpu::Instance::new(desc);
            let adapter=pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
            let (device,queue)=pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                required_features:crate::render_host::engine_required_features(&adapter),
                required_limits:redox_render::renderer::required_device_limits(&adapter.limits()),
                ..Default::default()
            })).unwrap();
            Some(crate::render_host::RenderHost::new(device,queue,&adapter,320,240))
        } else { None };
        let camera=redox_editor_viewport::EditorCamera {
            eye:Vec3::new(5.0,2.0,18.0),pitch:0.0,viewport_size:(320,240),..Default::default()
        };
        let capture=|gpu:&mut Option<crate::render_host::RenderHost>,window:&mut LinkedScenesWindow,label:&str| gpu.as_mut().map(|host| {
            if label=="Linked-Before" { click(window,7); }
            assert!(std::mem::take(&mut window.preview_requested));
            assert!(window.render_snapshot(host,&camera,Some(&assets),Some(&dir)));
            let out=std::env::var_os("REDOX_LINKED_FRAMES").map(std::path::PathBuf::from).unwrap_or_else(||dir.clone());
            std::fs::create_dir_all(&out).unwrap();
            let png=out.join(format!("{label}.png"));
            host.screenshot_to_png(&png).unwrap();
            image::open(png).unwrap().to_rgba8()
        });
        let initial=capture(&mut gpu,&mut window,"Linked-Before");
        window.edit_x=8.;
        click(&mut window,1);
        assert_eq!(window.session.as_ref().unwrap().instances()[0].root_translation,Some([8.,2.,3.]));
        let changed=capture(&mut gpu,&mut window,"Linked-Override");
        if initial.is_some() {
            let diff=initial.as_ref().unwrap().pixels().zip(changed.as_ref().unwrap().pixels()).filter(|(a,b)|a!=b).count();
            eprintln!("linked snapshot changed pixels: {diff}");
            assert!(diff>25);
        }
        click(&mut window,2);
        assert_eq!(window.session.as_ref().unwrap().instances()[0].root_translation,None);
        assert_eq!(capture(&mut gpu,&mut window,"Linked-Undo"),initial);
        click(&mut window,3);
        assert_eq!(capture(&mut gpu,&mut window,"Linked-Redo"),changed);
        click(&mut window,4);
        click(&mut window,0);
        assert_eq!(capture(&mut gpu,&mut window,"Linked-Reopen"),changed);
        let hidden=dir.join("Source.saved");
        std::fs::rename(&scene,&hidden).unwrap();
        let revision=window.session.as_ref().unwrap().preview_revision();
        click(&mut window,8);
        assert!(window.message.is_some());
        assert!(!window.preview_requested);
        assert_eq!(window.session.as_ref().unwrap().preview_revision(),revision);
        if let Some(host)=gpu.as_ref() {
            let path=dir.join("Linked-Missing-Last-Good.png");
            host.screenshot_to_png(&path).unwrap();
            assert_eq!(Some(image::open(&path).unwrap().to_rgba8()),changed);
            if let Some(out)=std::env::var_os("REDOX_LINKED_FRAMES") {
                std::fs::copy(&path,std::path::PathBuf::from(out).join(path.file_name().unwrap())).unwrap();
            }
        }
        // The restored source has a different visible child transform. The link
        // records, root override and active document remain unaffected.
        std::fs::rename(&hidden,&scene).unwrap();
        world.get_component_mut::<Transform>(part).unwrap().translation.y=1.5;
        SceneDocument::new("Linked geometry").save_as(&scene,&registry.lock(),&mut world).unwrap();
        click(&mut window,8);
        assert!(window.message.is_none());
        assert!(!window.session.as_ref().unwrap().dirty());
        let restored=capture(&mut gpu,&mut window,"Linked-Restored");
        if let (Some(a),Some(b))=(&changed,&restored) {
            let diff=a.pixels().zip(b.pixels()).filter(|(x,y)|x!=y).count();
            eprintln!("linked source restored, pixels changed vs last-good: {diff}");
            assert!(diff>25);
        }
        std::fs::write(&scene,&source_bytes).unwrap();
        click(&mut window,8);
        assert_eq!(capture(&mut gpu,&mut window,"Linked-Restored-Original"),changed);
        let reopened=LinkedAuthoring::open(&file,&registry.lock()).unwrap();
        assert_eq!(reopened.instances()[0].root_translation,Some([8.,2.,3.]));
        assert_eq!(reopened.instances()[1].root_translation,None);
        assert!(!window.preview_requested);
        window.sibling_source="../Source.scene.ron".into();
        click(&mut window,5);
        assert!(window.message.is_some());
        assert!(!window.preview_requested);
        assert_eq!(window.session.as_ref().unwrap().instances().len(),2);
        window.sibling_source="Source.scene.ron".into();
        click(&mut window,5);
        let added=window.session.as_ref().unwrap().instances()[2].actors.clone();
        assert_eq!(added.len(),2);
        assert_ne!(added[0].1,EntityGuid(10));
        assert_ne!(added[0].1,EntityGuid(20));
        click(&mut window,2);
        assert_eq!(window.session.as_ref().unwrap().instances().len(),2);
        click(&mut window,3);
        assert_eq!(window.session.as_ref().unwrap().instances()[2].actors,added);
        window.selected=2;
        click(&mut window,6);
        assert_eq!(window.session.as_ref().unwrap().instances().len(),2);
        click(&mut window,2);
        assert_eq!(window.session.as_ref().unwrap().instances()[2].actors,added);
        click(&mut window,3);
        assert_eq!(window.session.as_ref().unwrap().instances().len(),2);
        window.sibling_source="Source.scene.ron".into();
        click(&mut window,5);
        let persisted=window.session.as_ref().unwrap().instances()[2].actors.clone();
        click(&mut window,4);
        click(&mut window,0);
        let reopened=window.session.as_ref().unwrap();
        assert_eq!(reopened.instances()[2].actors,persisted);
        let id=persisted.iter().find(|pair|pair.0==EntityGuid(2)).unwrap().1;
        let reader=reopened.preview();
        let child=reader.all_entities().find(|&entity| reader.get_component::<EntityGuid>(entity)==Some(&id)).unwrap();
        assert_eq!(reader.get_component::<Transform>(child).unwrap().translation,Vec3::X);
        let parent=reader.get_component::<redox_ecs::Parent>(child).unwrap().0;
        assert_eq!(reader.get_component::<EntityGuid>(parent),Some(&persisted[0].1));
        assert_eq!(reopened.instances()[0].root_translation,Some([8.,2.,3.]));
        assert_eq!(reopened.instances()[1].root_translation,None);
        assert_eq!(std::fs::read(&scene).unwrap(),source_bytes);
        assert!(!std::fs::read_to_string(&file).unwrap().contains("components"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
