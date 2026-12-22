# Sourced by build.sh, build-linux.sh, build-macos.sh and stage-app.sh: the app's name in a template.

# with_app_name <name> <template> [html]: the template with {{APP_NAME}} filled in, on stdout. Any name will do: to sed
# a & in it means the text it matched ("Smith & Co" came out as "Smith {{APP_NAME}} Co"), and / ends its command. With
# html the name is written for an HTML page (&amp;).
with_app_name() {
    local name=$1
    if [ "${3:-}" = html ]; then
        name=$(printf '%s' "$name" | sed -e 's/&/\&amp;/g' -e 's/</\&lt;/g' -e 's/>/\&gt;/g')
    fi
    name=$(printf '%s' "$name" | sed -e 's/[\\&/]/\\&/g')
    sed "s/{{APP_NAME}}/$name/g" "$2"
}
