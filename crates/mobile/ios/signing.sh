# Xcode caches teams after account sign-in, before it creates a certificate.
ios_teams() {
    defaults export com.apple.dt.Xcode - 2>/dev/null |
        plutil -extract IDEProvisioningTeamByIdentifier json -o - - 2>/dev/null |
        jq -r 'keys[] | select(test("^[A-Z0-9]{10}$"))' 2>/dev/null || true
}

ios_certificate_teams() {
    # The certificate's organizational unit is the team ID. The name can
    # contain a different ID for the individual developer.
    security find-certificate -a -c "Apple Development:" -p 2>/dev/null |
        while IFS= read -r line; do
            pem="${pem:-}$line"$'\n'
            if [[ "$line" == "-----END CERTIFICATE-----" ]]; then
                openssl x509 -noout -subject -nameopt multiline <<<"$pem" |
                    awk '$1 == "organizationalUnitName" || $1 == "OU" {print $NF}'
                pem=""
            fi
        done | grep -E '^[A-Z0-9]{10}$' || true
}

ios_build() {
    local team="${KADE_IOS_TEAM:-}" project=crates/mobile/ios/Kade.xcodeproj
    local -a options=(-allowProvisioningUpdates -allowProvisioningDeviceRegistration)
    if [[ -n "${KADE_IOS_KEY_PATH:-}${KADE_IOS_KEY_ID:-}${KADE_IOS_ISSUER_ID:-}" ]]; then
        if [[ -z "${KADE_IOS_KEY_PATH:-}" || -z "${KADE_IOS_KEY_ID:-}" || -z "${KADE_IOS_ISSUER_ID:-}" || ! -r "$KADE_IOS_KEY_PATH" ]]; then
            echo "Set KADE_IOS_KEY_PATH to a readable .p8 file and set KADE_IOS_KEY_ID and KADE_IOS_ISSUER_ID." >&2
            return 1
        fi
        options+=(-authenticationKeyPath "$KADE_IOS_KEY_PATH" -authenticationKeyID "$KADE_IOS_KEY_ID"
            -authenticationKeyIssuerID "$KADE_IOS_ISSUER_ID")
    fi

    if [[ -z "$team" ]] && ! grep -Eq 'DEVELOPMENT_TEAM = "?[A-Z0-9]{10}"?;' "$project/project.pbxproj"; then
        team="$(ios_teams | sort -u)"
        if [[ -z "$team" ]]; then
            team="$(ios_certificate_teams | sort -u)"
        fi
        if [[ -z "$team" ]]; then
            echo "No signing team found. Sign in once in Xcode Settings → Apple Accounts, or set KADE_IOS_TEAM to your team ID." >&2
            return 1
        elif [[ "$team" == *$'\n'* ]]; then
            echo "Multiple signing teams found. Set KADE_IOS_TEAM to one of these IDs:" >&2
            echo "$team" >&2
            return 1
        fi
    fi
    if [[ -n "$team" ]]; then
        options+=("DEVELOPMENT_TEAM=$team")
    fi
    xcodebuild -project "$project" -scheme Kade -configuration Debug \
        -destination "platform=iOS,id=$1" -destination-timeout 300 -derivedDataPath "$2" \
        "${options[@]}" build
}
