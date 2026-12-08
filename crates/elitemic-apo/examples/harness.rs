//! Drives the APO through the calls audiodg.exe makes, in this process: create, Initialize,
//! formats, LockForProcess, APOProcess. `cargo run -p elitemic-apo --example harness`.

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    use std::ffi::c_void;
    use std::ptr;

    use windows::core::{implement, Interface, Ref, BOOL, GUID};
    use windows::Win32::Media::Audio::Apo::*;
    use windows::Win32::Media::Audio::WAVEFORMATEX;
    use windows::Win32::System::Com::IClassFactory;

    #[implement(IAudioMediaType)]
    struct Media(UNCOMPRESSEDAUDIOFORMAT);
    impl IAudioMediaType_Impl for Media_Impl {
        fn IsCompressedFormat(&self) -> windows::core::Result<BOOL> {
            Ok(false.into())
        }
        fn IsEqual(&self, _other: Ref<IAudioMediaType>) -> windows::core::Result<u32> {
            Ok(0)
        }
        fn GetAudioFormat(&self) -> *mut WAVEFORMATEX {
            ptr::null_mut()
        }
        fn GetUncompressedAudioFormat(&self, out: *mut UNCOMPRESSEDAUDIOFORMAT) -> windows::core::Result<()> {
            unsafe { *out = self.0 };
            Ok(())
        }
    }

    const CLSID: GUID = GUID::from_u128(0x2734462c_ebcf_4273_98ed_d9cf13a0a02d);
    const IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
    let channels = 2u32;
    let rate = 48_000.0f32;
    let frames = 480u32;

    let mut factory: *mut c_void = ptr::null_mut();
    unsafe { elitemic_apo::DllGetClassObject(&CLSID, &IClassFactory::IID, &mut factory) }.ok()?;
    let factory = unsafe { IClassFactory::from_raw(factory) };
    // Aggregated, as audiodg.exe does it; any object stands in for the outer one here.
    let outer: IAudioMediaType = Media(UNCOMPRESSEDAUDIOFORMAT::default()).into();
    let inner: windows::core::IUnknown = unsafe { factory.CreateInstance(&outer) }?;
    let apo: IAudioProcessingObject = inner.cast()?;
    println!("created (aggregated)");

    let mut init = [0u8; 88];
    init[..4].copy_from_slice(&88u32.to_le_bytes());
    init[4..20].copy_from_slice(&CLSID.to_u128().to_be_bytes());
    unsafe { apo.Initialize(&init) }?;
    println!("initialized");

    let format = UNCOMPRESSEDAUDIOFORMAT {
        guidFormatType: IEEE_FLOAT,
        dwSamplesPerFrame: channels,
        dwBytesPerSampleContainer: 4,
        dwValidBitsPerSample: 32,
        fFramesPerSecond: rate,
        dwChannelMask: 3,
    };
    let media: IAudioMediaType = Media(format).into();
    let accepted = unsafe { apo.IsInputFormatSupported(None, &media) }?;
    let accepted_out = unsafe { apo.IsOutputFormatSupported(Some(&media), &media) }?;
    println!("formats ok: {}", accepted.as_raw() == media.as_raw() && accepted_out.as_raw() == media.as_raw());

    let describe = |m: &IAudioMediaType| APO_CONNECTION_DESCRIPTOR {
        Type: APO_CONNECTION_BUFFER_TYPE_EXTERNAL,
        pBuffer: 0,
        u32MaxFrameCount: frames,
        pFormat: std::mem::ManuallyDrop::new(Some(m.clone())),
        u32Signature: 0,
    };
    let (input, output) = (describe(&media), describe(&media));
    let config: IAudioProcessingObjectConfiguration = inner.cast()?;
    unsafe { config.LockForProcess(&[&input as *const _], &[&output as *const _]) }?;
    println!("locked");

    let rt: IAudioProcessingObjectRT = inner.cast()?;
    let mut buffer = vec![0.01f32; (frames * channels) as usize];
    for _ in 0..300 {
        let mut prop = APO_CONNECTION_PROPERTY {
            pBuffer: buffer.as_mut_ptr() as usize,
            u32ValidFrameCount: frames,
            u32BufferFlags: BUFFER_VALID,
            u32Signature: 0,
        };
        let ip: *const APO_CONNECTION_PROPERTY = &prop;
        let mut op: *mut APO_CONNECTION_PROPERTY = &mut prop;
        unsafe { rt.APOProcess(1, &ip, 1, &mut op) };
    }
    println!("processed 3 s");
    unsafe { config.UnlockForProcess() }?;

    // A format the filter cannot process (16-bit PCM): accepted, bytes pass through unchanged.
    const PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
    let pcm = UNCOMPRESSEDAUDIOFORMAT { guidFormatType: PCM, dwBytesPerSampleContainer: 2, dwValidBitsPerSample: 16, ..format };
    let inner: windows::core::IUnknown = unsafe { factory.CreateInstance(&outer) }?;
    let apo: IAudioProcessingObject = inner.cast()?;
    unsafe { apo.Initialize(&init) }?;
    let media: IAudioMediaType = Media(pcm).into();
    unsafe { apo.IsInputFormatSupported(None, &media) }?;
    let (input, output) = (describe(&media), describe(&media));
    let config: IAudioProcessingObjectConfiguration = inner.cast()?;
    unsafe { config.LockForProcess(&[&input as *const _], &[&output as *const _]) }?;
    let rt: IAudioProcessingObjectRT = inner.cast()?;
    let original: Vec<u8> = (0..frames * channels * 2).map(|i| (i * 7) as u8).collect();
    let (mut src, mut dst) = (original.clone(), vec![0u8; original.len()]);
    let input_prop = APO_CONNECTION_PROPERTY { pBuffer: src.as_mut_ptr() as usize, u32ValidFrameCount: frames, u32BufferFlags: BUFFER_VALID, u32Signature: 0 };
    let mut output_prop = APO_CONNECTION_PROPERTY { pBuffer: dst.as_mut_ptr() as usize, ..input_prop };
    let ip: *const APO_CONNECTION_PROPERTY = &input_prop;
    let mut op: *mut APO_CONNECTION_PROPERTY = &mut output_prop;
    unsafe { rt.APOProcess(1, &ip, 1, &mut op) };
    println!("16-bit PCM passed through unchanged: {}", dst == original);
    unsafe { config.UnlockForProcess() }?;
    println!("unlocked; log: {}", elitemic_host::data_dir().join("apo.log").display());
    Ok(())
}

#[cfg(not(windows))]
fn main() {}
