#!/usr/bin/env bash
#
# Шаблон скрипта установки user-level systemd службы для ubuntu-layout-helper.
# Скопируйте этот файл в setup-service.local.sh для локального запуска.

set -euo pipefail

# Определение директорий
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

echo "[Ubuntu Helper Setup] Корень проекта: ${PROJECT_ROOT}"

CONFIG_PATH="${PROJECT_ROOT}/config/ubuntu-layout-helper.local.toml"
if [ ! -f "${CONFIG_PATH}" ]; then
    echo "[WARNING] Файл конфигурации ${CONFIG_PATH} не найден!"
    echo "Создайте его на основе config/ubuntu-layout-helper.example.toml перед запуском."
    CONFIG_PATH="${PROJECT_ROOT}/config/ubuntu-layout-helper.example.toml"
fi

BINARY_NAME="ubuntu-layout-helper"
SEARCH_PATHS=(
    "${PROJECT_ROOT}/target/release/${BINARY_NAME}"
    "${PROJECT_ROOT}/target/debug/${BINARY_NAME}"
)

HELPER_BINARY=""
for path in "${SEARCH_PATHS[@]}"; do
    if [ -f "${path}" ]; then
        HELPER_BINARY="${path}"
        break
    fi
done

if [ -z "${HELPER_BINARY}" ]; then
    echo "[ERROR] Исполняемый файл ${BINARY_NAME} не найден!"
    echo "Пожалуйста, соберите проект с помощью:"
    echo "  cargo build -p ubuntu-layout-helper --release"
    echo "или выполните отдельный шаг переноса runtime-кода, если он нужен вашей установке."
    exit 1
fi

echo "[Ubuntu Helper Setup] Найден бинарный файл: ${HELPER_BINARY}"

# Создаем директорию для пользовательских systemd-служб, если её нет
USER_SYSTEMD_DIR="${HOME}/.config/systemd/user"
mkdir -p "${USER_SYSTEMD_DIR}"

SERVICE_TEMPLATE="${SCRIPT_DIR}/ubuntu-layout-helper.service.example"
SERVICE_DEST="${USER_SYSTEMD_DIR}/ubuntu-layout-helper.service"

echo "[Ubuntu Helper Setup] Генерация службы в ${SERVICE_DEST}..."

# Подставляем реальные пути в шаблон
sed -e "s|<target-binary-path>|${HELPER_BINARY}|g" \
    -e "s|<target-config-path>|${CONFIG_PATH}|g" \
    "${SERVICE_TEMPLATE}" > "${SERVICE_DEST}"

echo "[Ubuntu Helper Setup] Служба успешно создана."
echo "Вы можете управлять службой с помощью следующих команд:"
echo "  systemctl --user daemon-reload"
echo "  systemctl --user enable ubuntu-layout-helper.service"
echo "  systemctl --user start ubuntu-layout-helper.service"
echo "  systemctl --user status ubuntu-layout-helper.service"
