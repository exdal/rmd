use base::types::Identifier;

use codegen::CompiledFunction;

use crate::{
    ExternalAccess, FaultKind, GenericValue, Intrinsic, IntrinsicType, eval::Evaluator, text::Unit, value::Src,
};

mod byond;
mod demir;
pub(crate) mod view_grid;

use byond::Result;

impl<'a> Evaluator<'a> {
    pub(crate) fn intrinsic_impl(
        &mut self, intrinsic: Intrinsic, src: Src, function: &'a CompiledFunction,
        args: Vec<(Option<Identifier>, GenericValue)>,
    ) -> Result<GenericValue> {
        let name = &self.function_name(function);
        let (args, named) = match intrinsic {
            // these take more names than they have parameters
            Intrinsic::Animate
            | Intrinsic::CtorFilter
            | Intrinsic::CtorImage
            | Intrinsic::CtorMutableAppearance
            | Intrinsic::CtorSound
            | Intrinsic::Rgb => (Vec::new(), args),
            _ if function.owner.segments.is_empty() => {
                (self.bind_arguments(self.parameter_names(function), args)?, Vec::new())
            },
            _ => (self.method_arguments(function, src, args)?, Vec::new()),
        };
        let optional_arg = |n: usize| args.get(n).cloned();
        let arg = |n: usize| optional_arg(n).unwrap_or_default();
        let text = |n: usize| args.get(n).and_then(GenericValue::text).unwrap_or_default();

        match intrinsic {
            Intrinsic::Call => self.dm_call(&args),
            Intrinsic::CallExt | Intrinsic::LoadExt => self.call_ext(name, &args),
            Intrinsic::Arglist => self.arglist(arg(0)),

            Intrinsic::WorldNew | Intrinsic::WorldDel | Intrinsic::WorldTopic | Intrinsic::WorldError => {
                Ok(GenericValue::Null)
            },

            Intrinsic::WorldIsSubscribed
            | Intrinsic::WorldGetScores
            | Intrinsic::WorldGetMedal
            | Intrinsic::WorldGetCredits => Ok(GenericValue::Null),
            Intrinsic::WorldIsBanned => Ok(false.into()),
            Intrinsic::WorldAddCredits | Intrinsic::WorldPayCredits => Ok(0.into()),
            Intrinsic::WorldSetScores | Intrinsic::WorldSetMedal | Intrinsic::WorldClearMedal => Ok(GenericValue::Null),
            Intrinsic::WorldProfile | Intrinsic::WorldGetConfig | Intrinsic::WorldSetConfig => Ok(GenericValue::Null),

            Intrinsic::WorldReboot
            | Intrinsic::WorldRepop
            | Intrinsic::WorldExport
            | Intrinsic::WorldImport
            | Intrinsic::WorldOpenPort => Err(self.fault(FaultKind::Blocked(name.into()))),

            Intrinsic::WorldFile2List => self.file2list(&arg(0), &arg(1)),

            Intrinsic::DatumNew
            | Intrinsic::DatumDel
            | Intrinsic::DatumTopic
            | Intrinsic::AtomClick
            | Intrinsic::AtomDblClick
            | Intrinsic::AtomMouseDown
            | Intrinsic::AtomMouseDrag
            | Intrinsic::AtomMouseDrop
            | Intrinsic::AtomMouseEntered
            | Intrinsic::AtomMouseExited
            | Intrinsic::AtomMouseMove
            | Intrinsic::AtomMouseUp
            | Intrinsic::AtomMouseWheel
            | Intrinsic::AtomEntered
            | Intrinsic::AtomExited
            | Intrinsic::AtomCrossed
            | Intrinsic::AtomUncrossed
            | Intrinsic::AtomStat
            | Intrinsic::MovableBump => Ok(GenericValue::Null),

            Intrinsic::DmNewIcon => Ok(arg(0)),
            Intrinsic::Block => self.block(&args),
            Intrinsic::Range | Intrinsic::Orange => self.range([arg(0), arg(1)], intrinsic == Intrinsic::Range),
            Intrinsic::View | Intrinsic::Oview => self.view([arg(0), arg(1)], intrinsic == Intrinsic::View),
            Intrinsic::DmIconSize => self.dm_icon_size(arg(0), self.number(&arg(1))?),
            Intrinsic::IconStates => self.icon_states(arg(0)),

            Intrinsic::DatumRead
            | Intrinsic::DatumWrite
            | Intrinsic::MovableMove
            | Intrinsic::MobLogin
            | Intrinsic::MobLogout
            | Intrinsic::ClientNew
            | Intrinsic::ClientDel
            | Intrinsic::ClientTopic
            | Intrinsic::ClientStat
            | Intrinsic::ClientCommand
            | Intrinsic::ClientImport
            | Intrinsic::ClientExport
            | Intrinsic::ClientAllowUpload
            | Intrinsic::ClientSoundQuery
            | Intrinsic::ClientMeasureText
            | Intrinsic::ClientMove
            | Intrinsic::ClientClick
            | Intrinsic::ClientDblClick
            | Intrinsic::ClientMouseDown
            | Intrinsic::ClientMouseDrag
            | Intrinsic::ClientMouseDrop
            | Intrinsic::ClientMouseEntered
            | Intrinsic::ClientMouseExited
            | Intrinsic::ClientMouseMove
            | Intrinsic::ClientMouseUp
            | Intrinsic::ClientMouseWheel
            | Intrinsic::ClientIsByondMember
            | Intrinsic::ClientCheckPassport
            | Intrinsic::ClientSendPage
            | Intrinsic::ClientGetAPI
            | Intrinsic::ClientSetAPI
            | Intrinsic::ClientRenderIcon
            | Intrinsic::SavefileNew
            | Intrinsic::SavefileFlush
            | Intrinsic::SavefileExportText
            | Intrinsic::SavefileImportText
            | Intrinsic::SavefileLock
            | Intrinsic::SavefileUnlock
            | Intrinsic::PixlocNew
            | Intrinsic::DmTurnIcon
            | Intrinsic::DmFlipIcon
            | Intrinsic::DmShiftIcon
            | Intrinsic::DmIconIntensity
            | Intrinsic::DmIconBlend
            | Intrinsic::DmIconSwapColor
            | Intrinsic::DmIconDrawBox
            | Intrinsic::DmIconInsert
            | Intrinsic::DmIconMapColors
            | Intrinsic::DmIconScale
            | Intrinsic::DmIconCrop
            | Intrinsic::DmIconGetPixel
            | Intrinsic::DmDatabase
            | Intrinsic::MakeGenerator => Err(self.fault(FaultKind::Blocked(name.into()))),

            Intrinsic::DemirProfile => self.profile(),
            Intrinsic::DemirTrusted => Ok((self.limits.external == ExternalAccess::Trusted).into()),

            // surely this function cannot get any larger
            Intrinsic::DemirNodeGroup => self.node_group(name, arg(0), arg(1), arg(2), arg(3), arg(4)),

            Intrinsic::DemirNodeOrientation => self.node_orientation(name, &args),

            Intrinsic::DemirRotatable => self.rotatable(name, &args),

            Intrinsic::DemirModularRoot => self.modular_root(name, &args),

            Intrinsic::DemirPlaceModular => self.place_modular(arg(0)),

            Intrinsic::DemirTomlDecode => self.toml_decode(text(0)),

            Intrinsic::DemirDefineGroup => self.define_group(name, &args),

            Intrinsic::DemirMapPath => self.map_path(),

            Intrinsic::DemirEmbedIcon => self.embed_icon(name),

            Intrinsic::DemirRebake
            | Intrinsic::DemirModularPreview
            | Intrinsic::DemirSetModularPreview
            | Intrinsic::ImguiDockspace
            | Intrinsic::ImguiSetNextWindowDock
            | Intrinsic::ImguiSetNextWindowSize
            | Intrinsic::ImguiBegin
            | Intrinsic::ImguiEnd
            | Intrinsic::ImguiText
            | Intrinsic::ImguiTextColored
            | Intrinsic::ImguiButton
            | Intrinsic::ImguiCheckbox
            | Intrinsic::ImguiRadio
            | Intrinsic::ImguiSlider
            | Intrinsic::ImguiDrag
            | Intrinsic::ImguiInputText
            | Intrinsic::ImguiSeparator
            | Intrinsic::ImguiSameLine
            | Intrinsic::ImguiTree
            | Intrinsic::ImguiTreeEnd
            | Intrinsic::ImguiCollapsingHeader
            | Intrinsic::ImguiMousePopup
            | Intrinsic::ImguiOpenPopup
            | Intrinsic::ImguiBeginPopup
            | Intrinsic::ImguiEndPopup => self.imgui(intrinsic, name, args),

            // Both play out over time, and a bake shows the appearance from before either starts
            Intrinsic::Animate | Intrinsic::Flick => Ok(GenericValue::Null),

            Intrinsic::Browse
            | Intrinsic::BrowseRsc
            | Intrinsic::Fcopy
            | Intrinsic::Fdel
            | Intrinsic::Ftp
            | Intrinsic::Link
            | Intrinsic::Shell
            | Intrinsic::Shutdown
            | Intrinsic::Text2file
            | Intrinsic::Winget
            | Intrinsic::Winset => Err(self.fault(FaultKind::Blocked(name.into()))),

            Intrinsic::Sleep => Err(self.fault(FaultKind::Sleep)),

            Intrinsic::CtorImage => self.construct_intrinsic(IntrinsicType::Image, named),
            Intrinsic::CtorMutableAppearance => self.construct_intrinsic(IntrinsicType::MutableAppearance, named),
            Intrinsic::Issaved => Ok(self.is_saved(&arg(0), &arg(1)).into()),

            Intrinsic::FcopyRsc => Ok(arg(0)),

            Intrinsic::ListAdd
            | Intrinsic::ListCopy
            | Intrinsic::ListCut
            | Intrinsic::ListFind
            | Intrinsic::ListInsert
            | Intrinsic::ListJoin
            | Intrinsic::ListRemove
            | Intrinsic::ListRemoveAll
            | Intrinsic::ListSwap
            | Intrinsic::ListSplice => {
                let id = src.list().ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
                self.list_builtin(intrinsic, id, args)
            },

            Intrinsic::AlistAdd
            | Intrinsic::AlistCopy
            | Intrinsic::AlistCut
            | Intrinsic::AlistFind
            | Intrinsic::AlistInsert
            | Intrinsic::AlistJoin
            | Intrinsic::AlistRemove
            | Intrinsic::AlistRemoveAll
            | Intrinsic::AlistSwap
            | Intrinsic::AlistSplice => {
                let id = src.list().ok_or_else(|| self.fault(FaultKind::InvalidReference))?;
                self.alist_builtin(intrinsic, id, args)
            },

            Intrinsic::Nameof => self.nameof(arg(0)),
            Intrinsic::File2text => self.file2text(&arg(0)),
            Intrinsic::Fexists => self.fexists(&arg(0)),
            Intrinsic::CtorFile => self.file(&arg(0), text(0)),
            Intrinsic::Flist => self.flist(&arg(0)),

            Intrinsic::Isfile => Ok(self.isfile(&arg(0)).into()),
            Intrinsic::Text => self.dm_text(arg(0)),
            Intrinsic::Isnull => Ok(self.isnull(&arg(0)).into()),
            Intrinsic::Isnum => Ok(self.isnum(&arg(0)).into()),
            Intrinsic::Istext => Ok(self.istext(&arg(0)).into()),
            Intrinsic::Islist => Ok(self.islist(&arg(0)).into()),
            Intrinsic::Isicon => Ok(self.isicon(arg(0)).into()),
            Intrinsic::Ispath => Ok(self.ispath(arg(0), optional_arg(1)).into()),
            Intrinsic::Istype => Ok(self.istype(arg(0), arg(1)).into()),
            Intrinsic::Isturf
            | Intrinsic::Isarea
            | Intrinsic::Ismovable
            | Intrinsic::Isobj
            | Intrinsic::Ismob
            | Intrinsic::Isloc => Ok(self.is_atom_kind(intrinsic, &arg(0)).into()),
            Intrinsic::Length => Ok(self.length(arg(0), Unit::Bytes).into()),
            Intrinsic::LengthChar => Ok(self.length(arg(0), Unit::Chars).into()),
            Intrinsic::Typesof => self.typesof(args),
            Intrinsic::Text2path => Ok(self.text2path(text(0))),
            Intrinsic::Min | Intrinsic::Max => self.min_max(intrinsic, args),
            Intrinsic::Abs => self.abs(&arg(0)),
            Intrinsic::Ceil => self.ceil(&arg(0)),
            Intrinsic::Floor => self.floor(&arg(0)),
            Intrinsic::Sqrt => self.sqrt(&arg(0)),
            Intrinsic::Round => self.round(&args),
            Intrinsic::Clamp => self.clamp(&arg(0), &arg(1), &arg(2)),
            Intrinsic::Rand => self.rand(&args),
            Intrinsic::Prob => self.prob(&arg(0)),
            Intrinsic::GetStep => self.get_step(&args),
            Intrinsic::GetDir | Intrinsic::GetDist => self.get_dir_dist(intrinsic, arg(0), arg(1)),
            Intrinsic::Locate => self.locate(&args),
            Intrinsic::Turn => self.turn(&arg(0), &arg(1)),
            Intrinsic::Rgb => self.rgb(named),
            Intrinsic::Rgb2num
                if args
                    .iter()
                    .skip(1)
                    .all(|space| matches!(space, GenericValue::Null) || space.num() == Some(0.0)) =>
            {
                self.rgb2num(name, arg(0))
            },
            Intrinsic::Rgb2num => Err(self.fault(FaultKind::Blocked(name.into()))),
            Intrinsic::Num2text => self.num2text(&arg(0), optional_arg(1), optional_arg(2)),
            Intrinsic::Text2num => self.text2num(arg(0), optional_arg(1)),
            Intrinsic::Uppertext => self.uppertext(text(0)),
            Intrinsic::Lowertext => self.lowertext(text(0)),
            Intrinsic::Sorttext | Intrinsic::SorttextEx => self.sorttext(intrinsic, text(0), text(1)),
            Intrinsic::Copytext => self.copytext(&args, Unit::Bytes),
            Intrinsic::CopytextChar => self.copytext(&args, Unit::Chars),
            Intrinsic::Findtext
            | Intrinsic::FindtextEx
            | Intrinsic::Findlasttext
            | Intrinsic::FindlasttextEx
            | Intrinsic::FindtextChar
            | Intrinsic::FindtextExChar
            | Intrinsic::FindlasttextChar
            | Intrinsic::FindlasttextExChar => self.findtext(intrinsic, &args),
            Intrinsic::Replacetext | Intrinsic::ReplacetextEx => self.replacetext(intrinsic, &args),
            Intrinsic::Splittext => self.splittext(text(0), text(1)),
            Intrinsic::Params2list => self.params2list(text(0)),
            Intrinsic::JsonDecode => self.json_decode(text(0)),
            Intrinsic::JsonEncode => self.json_encode(&arg(0), arg(1).num().unwrap_or(0.0) as u32),
            Intrinsic::Ref => self.ref_text(&arg(0)),
            Intrinsic::Hascall => Ok(self.hascall(arg(0), text(1)).into()),
            Intrinsic::Crash => self.crash(arg(0)),
            Intrinsic::ValuesSum => Ok(self.values_sum(&arg(0))),
            Intrinsic::ValuesProduct => Ok(self.values_product(&arg(0))),
            Intrinsic::ValuesDot => Ok(self.values_dot(&arg(0), &arg(1))),
            Intrinsic::ValuesCutUnder | Intrinsic::ValuesCutOver => {
                self.values_cut(intrinsic, &arg(0), &arg(1), arg(2).truthy())
            },
            Intrinsic::CtorIcon => self.icon(self.parameter_names(function), args),
            Intrinsic::CtorSound => self.sound(named),
            Intrinsic::CtorMatrix => self.dm_matrix(args),
            Intrinsic::CtorVector => self.vector_call(None, &args),
            Intrinsic::VectorNew => self.vector_call(src.object(), &args),
            Intrinsic::VectorCross
            | Intrinsic::VectorDot
            | Intrinsic::VectorInterpolate
            | Intrinsic::VectorNormalize
            | Intrinsic::VectorTurn => self.vector_proc(intrinsic, src.object(), &args),
            Intrinsic::CtorRegex => self.regex(&args),

            Intrinsic::Trimtext => self.trimtext(text(0)),
            Intrinsic::Ckey | Intrinsic::CkeyEx => self.ckey(intrinsic, text(0)),
            Intrinsic::Cmptext | Intrinsic::CmptextEx => self.cmptext(intrinsic, &args),
            Intrinsic::Addtext => self.addtext(&args),
            Intrinsic::Jointext => self.jointext(&args),
            Intrinsic::Text2ascii => self.text2ascii(&args, Unit::Bytes),
            Intrinsic::Text2asciiChar => self.text2ascii(&args, Unit::Chars),
            Intrinsic::Ascii2text => self.ascii2text(&arg(0)),

            Intrinsic::Sin => self.sin(&arg(0)),
            Intrinsic::Cos => self.cos(&arg(0)),
            Intrinsic::Tan => self.tan(&arg(0)),
            Intrinsic::Arcsin => self.arcsin(&arg(0)),
            Intrinsic::Arccos => self.arccos(&arg(0)),
            Intrinsic::Arctan => self.arctan(&args),
            Intrinsic::Log => self.log(&args),
            Intrinsic::Sign => self.sign(&arg(0)),
            Intrinsic::Lerp => self.lerp(&arg(0), &arg(1), &arg(2)),
            Intrinsic::Fract => self.fract(&arg(0)),
            Intrinsic::Trunc => self.trunc(&arg(0)),
            Intrinsic::Isnan => self.isnan(&arg(0)),
            Intrinsic::Isinf => self.isinf(&arg(0)),

            // codegen turns `alist(...)` into `Op::MakeAlist`
            Intrinsic::CtorAlist => Err(self.fault(FaultKind::Unsupported(name.into()))),

            Intrinsic::Alert
            | Intrinsic::Astype
            | Intrinsic::BoundPixloc
            | Intrinsic::BoundsDist
            | Intrinsic::Bounds
            | Intrinsic::DmDbClose
            | Intrinsic::DmDbColumns
            | Intrinsic::DmDbConnect
            | Intrinsic::DmDbErrorMsg
            | Intrinsic::DmDbExecute
            | Intrinsic::DmDbIsConnected
            | Intrinsic::DmDbNewCon
            | Intrinsic::DmDbNewQuery
            | Intrinsic::DmDbNextRow
            | Intrinsic::DmDbQuote
            | Intrinsic::DmDbRowCount
            | Intrinsic::DmDbRowsAffected
            | Intrinsic::CtorFilter
            | Intrinsic::Ftime
            | Intrinsic::GetStepAway
            | Intrinsic::GetStepRand
            | Intrinsic::GetStepsTo
            | Intrinsic::GetStepTo
            | Intrinsic::GetStepTowards
            | Intrinsic::CtorGenerator
            | Intrinsic::Gradient
            | Intrinsic::Hearers
            | Intrinsic::HtmlDecode
            | Intrinsic::HtmlEncode
            | Intrinsic::Ispointer
            | Intrinsic::Lentext
            | Intrinsic::List2params
            | Intrinsic::LoadResource
            | Intrinsic::Md5
            | Intrinsic::Missile
            | Intrinsic::CtorNewlist
            | Intrinsic::NoiseHash
            | Intrinsic::NonspantextChar
            | Intrinsic::Nonspantext
            | Intrinsic::Obounds
            | Intrinsic::Ohearers
            | Intrinsic::Output
            | Intrinsic::Oviewers
            | Intrinsic::CtorPixloc
            | Intrinsic::RandSeed
            | Intrinsic::Refcount
            | Intrinsic::ReplacetextChar
            | Intrinsic::ReplacetextExChar
            | Intrinsic::Roll
            | Intrinsic::Run
            | Intrinsic::Sha1
            | Intrinsic::SpantextChar
            | Intrinsic::Spantext
            | Intrinsic::SplicetextChar
            | Intrinsic::Splicetext
            | Intrinsic::SplittextChar
            | Intrinsic::Startup
            | Intrinsic::Stat
            | Intrinsic::Statpanel
            | Intrinsic::StepAway
            | Intrinsic::StepRand
            | Intrinsic::Step
            | Intrinsic::StepTo
            | Intrinsic::StepTowards
            | Intrinsic::Time2text
            | Intrinsic::UrlDecode
            | Intrinsic::UrlEncode
            | Intrinsic::Viewers
            | Intrinsic::WalkAway
            | Intrinsic::WalkRand
            | Intrinsic::Walk
            | Intrinsic::WalkTo
            | Intrinsic::WalkTowards
            | Intrinsic::Winclone
            | Intrinsic::Winexists
            | Intrinsic::Winshow => Err(self.fault(FaultKind::Blocked(name.into()))),
        }
    }
}
