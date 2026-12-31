//! What `hdiutil` and `diskutil` print, for the tests. A Rust file because the Nix build leaves
//! others out of its sources.

/// `hdiutil info -plist` with an encrypted APFS image, a read-only HFS+ one,
/// one attached with nothing open, and one of the system's own.
pub(super) const INFO: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>framework</key>
	<string>710.60.3</string>
	<key>images</key>
	<array>
		<dict>
			<key>diskimages2</key>
			<false/>
			<key>hdid-pid</key>
			<integer>44048</integer>
			<key>image-encrypted</key>
			<true/>
			<key>image-path</key>
			<string>/Users/ann/Documents/Tom &amp; Ann.dmg</string>
			<key>image-type</key>
			<string>read/write</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>content-hint</key>
					<string>7C3457EF-0000-11AA-AA11-00306543ECAC</string>
					<key>dev-entry</key>
					<string>/dev/disk8s1</string>
				</dict>
				<dict>
					<key>content-hint</key>
					<string>41504653-0000-11AA-AA11-00306543ECAC</string>
					<key>dev-entry</key>
					<string>/dev/disk10s1</string>
					<key>mount-point</key>
					<string>/Volumes/Our Books</string>
				</dict>
				<dict>
					<key>content-hint</key>
					<string>GUID_partition_scheme</string>
					<key>dev-entry</key>
					<string>/dev/disk8</string>
				</dict>
				<dict>
					<key>content-hint</key>
					<string>EF57347C-0000-11AA-AA11-00306543ECAC</string>
					<key>dev-entry</key>
					<string>/dev/disk10</string>
				</dict>
			</array>
			<key>writeable</key>
			<true/>
		</dict>
		<dict>
			<key>diskimages2</key>
			<false/>
			<key>hdid-pid</key>
			<integer>51854</integer>
			<key>image-encrypted</key>
			<false/>
			<key>image-path</key>
			<string>/Users/ann/old.dmg</string>
			<key>image-type</key>
			<string>UDIF read-only compressed (zlib)</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>content-hint</key>
					<string>48465300-0000-11AA-AA11-00306543ECAC</string>
					<key>dev-entry</key>
					<string>/dev/disk12s1</string>
					<key>mount-point</key>
					<string>/Volumes/Our Books 1</string>
				</dict>
				<dict>
					<key>content-hint</key>
					<string>GUID_partition_scheme</string>
					<key>dev-entry</key>
					<string>/dev/disk12</string>
				</dict>
			</array>
			<key>writeable</key>
			<false/>
		</dict>
		<dict>
			<key>diskimages2</key>
			<false/>
			<key>hdid-pid</key>
			<integer>54217</integer>
			<key>image-encrypted</key>
			<true/>
			<key>image-path</key>
			<string>/Users/ann/idle.sparsebundle</string>
			<key>image-type</key>
			<string>sparse bundle disk image</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>content-hint</key>
					<string>GUID_partition_scheme</string>
					<key>dev-entry</key>
					<string>/dev/disk14</string>
				</dict>
				<dict>
					<key>content-hint</key>
					<string>7C3457EF-0000-11AA-AA11-00306543ECAC</string>
					<key>dev-entry</key>
					<string>/dev/disk14s1</string>
				</dict>
				<dict>
					<key>content-hint</key>
					<string>EF57347C-0000-11AA-AA11-00306543ECAC</string>
					<key>dev-entry</key>
					<string>/dev/disk15</string>
				</dict>
				<dict>
					<key>content-hint</key>
					<string>41504653-0000-11AA-AA11-00306543ECAC</string>
					<key>dev-entry</key>
					<string>/dev/disk15s1</string>
				</dict>
			</array>
			<key>writeable</key>
			<true/>
		</dict>
		<dict>
			<key>diskimages2</key>
			<false/>
			<key>image-encrypted</key>
			<false/>
			<key>image-path</key>
			<string>/System/Library/x.dmg</string>
			<key>image-type</key>
			<string>read-only</string>
			<key>system-entities</key>
			<array>
				<dict>
					<key>content-hint</key>
					<string>GUID_partition_scheme</string>
					<key>dev-entry</key>
					<string>/dev/disk4</string>
				</dict>
				<dict>
					<key>content-hint</key>
					<string>7C3457EF-0000-11AA-AA11-00306543ECAC</string>
					<key>dev-entry</key>
					<string>/dev/disk4s1</string>
					<key>mount-point</key>
					<string>/Library/Developer/x</string>
				</dict>
			</array>
			<key>writeable</key>
			<false/>
		</dict>
	</array>
	<key>vendor</key>
	<string>Apple</string>
</dict>
</plist>
"#;

/// `diskutil image --stdinpassphrase --plist attach` on an encrypted ASIF image.
#[cfg(unix)]
pub(super) const ASIF_ATTACHED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>system-entities</key>
	<array>
		<dict>
			<key>content-hint</key>
			<string>GUID_partition_scheme</string>
			<key>dev-entry</key>
			<string>disk8</string>
			<key>size</key>
			<integer>99999744</integer>
		</dict>
		<dict>
			<key>content-hint</key>
			<string>Apple_APFS</string>
			<key>dev-entry</key>
			<string>disk8s1</string>
			<key>size</key>
			<integer>99958784</integer>
		</dict>
		<dict>
			<key>content-hint</key>
			<string>Apple_APFS_Container</string>
			<key>dev-entry</key>
			<string>disk10</string>
			<key>size</key>
			<integer>99958784</integer>
		</dict>
		<dict>
			<key>content-hint</key>
			<string>Apple_APFS_Volume</string>
			<key>dev-entry</key>
			<string>disk10s1</string>
			<key>filesystem-name</key>
			<string>APFS</string>
			<key>filesystem-type</key>
			<string>apfs</string>
			<key>mount-point</key>
			<string>/Volumes/Our Books</string>
			<key>size</key>
			<integer>99958784</integer>
			<key>volume-name</key>
			<string>Our Books</string>
		</dict>
	</array>
</dict>
</plist>
"#;

/// `hdiutil info -plist` while that image is attached.
#[cfg(unix)]
pub(super) const ASIF_INFO: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>images</key>
	<array>
		<dict>
			<key>autodiskmount</key>
			<false/>
			<key>blockcount</key>
			<integer>195312</integer>
			<key>blocksize</key>
			<integer>512</integer>
			<key>diskimages2</key>
			<true/>
			<key>hdid-pid</key>
			<integer>46476</integer>
			<key>image-encrypted</key>
			<true/>
			<key>image-path</key>
			<string>/Users/ann/Documents/Our Books.asif</string>
			<key>image-type</key>
			<string>read/write disk image</string>
			<key>owner-mode</key>
			<integer>384</integer>
			<key>removable</key>
			<true/>
			<key>system-entities</key>
			<array>
				<dict>
					<key>content-hint</key>
					<string>GUID_partition_scheme</string>
					<key>dev-entry</key>
					<string>/dev/disk8</string>
				</dict>
				<dict>
					<key>content-hint</key>
					<string>7C3457EF-0000-11AA-AA11-00306543ECAC</string>
					<key>dev-entry</key>
					<string>/dev/disk8s1</string>
				</dict>
				<dict>
					<key>content-hint</key>
					<string>EF57347C-0000-11AA-AA11-00306543ECAC</string>
					<key>dev-entry</key>
					<string>/dev/disk10</string>
				</dict>
				<dict>
					<key>content-hint</key>
					<string>41504653-0000-11AA-AA11-00306543ECAC</string>
					<key>dev-entry</key>
					<string>/dev/disk10s1</string>
					<key>mount-point</key>
					<string>/Volumes/Our Books</string>
				</dict>
			</array>
			<key>writeable</key>
			<true/>
		</dict>
	</array>
</dict>
</plist>
"#;
