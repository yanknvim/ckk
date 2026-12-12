cmake_minimum_required(VERSION 3.16)
project(fcitx5-ckk VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

find_package(ECM REQUIRED NO_MODULE)
set(CMAKE_MODULE_PATH ${ECM_MODULE_PATH} ${CMAKE_MODULE_PATH})

include(GNUInstallDirs)

find_package(Fcitx5Core REQUIRED)
find_package(nlohmann_json REQUIRED)

set(CKKD_DEFAULT_BIN "" CACHE STRING "Default path to ckkd binary")

add_library(ckk MODULE
    src/ckk_client.cpp
    src/ckk_engine.cpp
)

if(CKKD_DEFAULT_BIN)
    target_compile_definitions(ckk PRIVATE CKKD_DEFAULT_BIN="${CKKD_DEFAULT_BIN}")
endif()

set_target_properties(ckk PROPERTIES PREFIX "")

target_include_directories(ckk PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/src
)

target_link_libraries(ckk
    Fcitx5::Core
    nlohmann_json::nlohmann_json
)

install(TARGETS ckk DESTINATION "${FCITX_INSTALL_ADDONDIR}")

configure_file(
    "${CMAKE_CURRENT_SOURCE_DIR}/data/ckk-addon.conf.in"
    "${CMAKE_CURRENT_BINARY_DIR}/ckk.conf"
    @ONLY
)
configure_file(
    "${CMAKE_CURRENT_SOURCE_DIR}/data/ckk.conf.in"
    "${CMAKE_CURRENT_BINARY_DIR}/ckk-im.conf"
    @ONLY
)

install(
    FILES "${CMAKE_CURRENT_BINARY_DIR}/ckk.conf"
    DESTINATION "${FCITX_INSTALL_PKGDATADIR}/addon"
)
install(
    FILES "${CMAKE_CURRENT_BINARY_DIR}/ckk-im.conf"
    DESTINATION "${FCITX_INSTALL_PKGDATADIR}/inputmethod"
    RENAME "ckk.conf"
)
foreach(icon_name
    fcitx-ckk
    fcitx-ckk-hiragana
    fcitx-ckk-katakana
    fcitx-ckk-halfwidth-katakana
    fcitx-ckk-latin
)
    install(
        FILES "${CMAKE_CURRENT_SOURCE_DIR}/data/${icon_name}.svg"
        DESTINATION "${CMAKE_INSTALL_DATADIR}/icons/hicolor/scalable/apps"
    )
    install(
        FILES "${CMAKE_CURRENT_SOURCE_DIR}/data/${icon_name}.svg"
        DESTINATION "${CMAKE_INSTALL_DATADIR}/icons/hicolor/scalable/apps"
        RENAME "org.fcitx.Fcitx5.${icon_name}.svg"
    )
endforeach()
